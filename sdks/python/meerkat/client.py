"""Meerkat client — spawns rkat-rpc and communicates via JSON-RPC.

Example::

    async with MeerkatClient() as client:
        session = await client.create_session("Hello!")
        print(session.text)

        result = await session.turn("Tell me more")
        print(result.text)

        async with session.stream("Explain in detail") as events:
            async for event in events:
                match event:
                    case TextDelta(delta=chunk):
                        print(chunk, end="")
            print()
"""

from __future__ import annotations

import asyncio
import hashlib
import http.client
import json
import logging
import os
import platform
import shutil
import sys
import tempfile
import time
import urllib.parse
import urllib.request
import warnings
from collections.abc import Awaitable, Iterator
from contextlib import contextmanager
from dataclasses import dataclass, fields, is_dataclass
from pathlib import Path
from typing import IO, Any, Callable, Literal, cast, get_args, get_origin
from urllib.error import URLError

# Python 3.10 has no typing.NotRequired, and its TypedDict ignores it.
if sys.version_info >= (3, 11):
    from typing import NotRequired, TypedDict
else:
    from typing_extensions import NotRequired, TypedDict

from . import _release_archive, _rkat_rpc_digests
from .errors import BinaryIntegrityError, CapabilityUnavailableError, MeerkatError
from .event_envelope import parse_agent_event_envelope
from .events import (
    RealtimeMessageOrigin,
    Usage,
    _parse_skill_key,
    _parse_skill_resolution_failure_reason,
    _parse_usage,
)
from .guidance import SessionGuidanceStatus, parse_session_guidance_status
from .instructions import (
    InstructionTarget,
    MobInstructionStatus,
    MobInstructionWriteResult,
    SessionInstructionStatus,
    SessionInstructionWriteResult,
    parse_mob_instruction_status,
    parse_mob_instruction_write_result,
    parse_session_instruction_status,
    parse_session_instruction_write_result,
)
from .member_inbox import parse_member_inbox
from .no_action import parse_no_action_record
from .reasoning_effort import ReasoningEffortLevel, parse_reasoning_effort_report
from .generated.rpc_contracts import RpcRequest
from .generated.types import (
    CreateSessionParams,
    StartTurnParams,
    WireSkillRef,
    CONTRACT_VERSION,
    ApprovalDecideParams,
    ApprovalGetParams,
    ApprovalRequestParams,
    ArtifactDownloadParams,
    ArtifactIdParams,
    AttentionListRequest,
    AttentionListResult,
    BridgeLiveControlOutcome,
    BridgeLiveControlVerb,
    CallbackToolDefinition,
    CapabilitiesResponse,
    CommsSendResult,
    ConfigPatchParams,
    ConfigSetParams,
    ConfigWriteResult,
    CreateProfileParams,
    CreateScheduleRequest,
    DecisionPresentationRequest,
    DeviceStartParams,
    EventsLatestCursorParams,
    EventsListSinceParams,
    EventsSnapshotParams,
    GoalStatusRequest,
    GoalStatusResult,
    InterruptResult,
    StopRunParams,
    StopRunResult,
    CompactSessionParams,
    CompactSessionResult,
    WireCompactionRequestOutcome,
    RecallInputResult,
    WireQueuedInputRecall,
    WireNoActionRecord,
    ToolDispatchAdmissionSource,
    ToolDispatchSettlementFailure,
    ToolDispatchTerminalErrorKind,
    WireRunStopReceipt,
    JobArtifactRef,
    JobHealthCoverage,
    JobHealthSummary,
    JobProgress,
    JobRunner,
    JobsArtifactsParams,
    JobsArtifactsResult,
    JobsCancelParams,
    JobsCancelResult,
    JobsGetParams,
    JobsGetResult,
    JobsHealthResult,
    JobsListParams,
    JobsListResult,
    JobsProgressParams,
    JobsProgressResult,
    JobsResultParams,
    JobsResultResult,
    JobsRetryParams,
    JobsRetryResult,
    JobsSubscribeParams,
    JobsSubscribeResult,
    JobSummary,
    JobsUnsubscribeParams,
    JobsUnsubscribeResult,
    JobTerminalResult,
    LiveBridgeEffectKind,
    LiveBridgeEffectOutcome,
    LiveCloseResult,
    LiveCloseStatus,
    LiveOpenResult,
    LivePlaybackCompleteResult,
    LivePlaybackCompleteStatus,
    LiveRefreshResult,
    LiveRefreshStatus,
    LiveStatusResult,
    McpServerConfig,
    MobBindHostParams,
    MobBindHostResult,
    MobClaimCallbackRouteResult,
    MobConcludeObjectiveParams,
    MobConcludeObjectiveResult,
    MobDefinitionInput,
    MobFlowRunResult,
    MobGrantScopesParams,
    MobHardCancelParams,
    MobStopMemberRunParams,
    MobStopMemberRunResult,
    MobCompactMemberParams,
    MobCompactMemberResult,
    MobMemberInboxResult,
    MobKeepNotRecorded,
    MobReleaseMemberResult,
    MobReportingMember,
    MobRetireMemberResult,
    MobHostStatus,
    MobIdParams,
    MobIngressInteractionParams,
    MetaJobCancelAckParams,
    MetaJobCheckpointParams,
    MetaJobCompleteParams,
    MetaJobFailParams,
    MetaJobHeartbeatParams,
    MetaJobMutationResult,
    MetaJobProgressParams,
    MobMemberHistoryParams,
    MobMemberHistoryResult,
    MobMemberJobParams,
    MobMemberJobResult,
    MobMemberToolDeclarationParams,
    MobApplyMemberToolDeclarationParams,
    MobAdoptMemberIdentityDeclarationParams,
    MobResolveIdentityConvergenceBlockParams,
    MobMemberLiveChannelParams,
    MobMemberLiveControlParams,
    MobMemberLiveOpenParams,
    MobMemberLiveStatusParams,
    MobMemberParams,
    MobForkMemberResult,
    MobRevokeHostParams,
    MobRevokeHostResult,
    MobRevokeScopesParams,
    MobRestoreRetryResult,
    MobRotateSupervisorResult,
    MobStandingResult,
    MobRouteInstallsResult,
    MobRunParams,
    MobRunResult,
    MobRunResultParams,
    MobSpawnManyFailedResult,
    MobSpawnManyParams,
    MobSpawnManyResult,
    MobSpawnManyResultEntry,
    MobSpawnManySpawnedResult,
    MobSpawnSpecParams,
    MobStreamCursor,
    MobTurnStartParams,
    MobUnwireParams,
    MobWireParams,
    MobWireMembersBatchEdge,
    MobWireMembersBatchResult,
    MonitorsStartParams,
    MonitorsStartResult,
    PeerDeliveryOutcome,
    PeerIngressTerminalOutcomeKind,
    PublicTurnToolOverlay,
    RealtimeTurningMode,
    ScheduleToolCallParams,
    ServerCapabilities,
    SkillEntry,
    SkillListResponse,
    SkillSourceProvenance,
    ToolsRegisterParams,
    ToolsRegisterResult,
    UpdateScheduleParams,
    WireAuthBindingRef,
    WireContentInput,
    WireHistoryRow,
    WireHostBindingDescriptor,
    WireHostBindPhase,
    WireHostCapabilityFlags,
    WireLiveChannelCapabilities,
    WireLiveOpenAdvisory,
    WireMemberHistoryPageBody,
    WireMemberLaunchMode,
    WireMemberProgressSnapshot,
    WireMobBackendKind,
    WireMobKickoffNotices,
    WireMobProfile,
    WireMobRuntimeMode,
    WireProjectionProvenance,
    WireReachability,
    WireMemberPreviewUnavailable,
    WireMemberRegistrationHookCall,
    WireMemberCustodyDeferralCause,
    WireMemberCustodyRestore,
    WireExternalRouteInstallObligation,
    WireRouteInstallObligation,
    WireRuntimeBinding,
    WireToolAccessPolicy,
    WireToolFilter,
    WireIdentityConvergenceMode,
    WireMemberToolDeclaration,
    WorkEventsResult,
    WorkItemsResult,
    WorkWaitStatusPage,
    WorkWaitStatusRequest,
    WireLiveProviderInputLatency,
    WireLiveProviderInputLatencyReading,
)
from .generated.types import (
    SessionForkResult as RpcSessionForkResult,
)
from .generated.types import (
    SkillKey as WireSkillKey,
)
from .generated.types import (
    SystemPromptUpdateResult as RpcSystemPromptUpdateResult,
)
from .generated.types import (
    UpdateSystemPromptParams as RpcUpdateSystemPromptParams,
)
from .generated.version_compat import (
    is_compatible_with as _generated_is_compatible_with,
)
from .mob import (
    Mob,
    MobBoundedHelperResult,
    MobHelperResult,
    MobKickoffMemberSnapshot,
    MobLifecycleAction,
    MobMember,
    MobMemberCustodyDeferral,
    MobMemberPreviewUnavailableUnknown,
    MobMemberRef,
    MobMemberSnapshot,
    MobPeerConnectivity,
    MobPeerConnectivitySnapshot,
    MobReadyMemberSnapshot,
    MobRespawnResult,
    MobSpawnResult,
    MobSpawnSpec,
    MobUnreachablePeer,
    MobWireMembersBatchEdgeInput,
    WorkOrigin,
)
from .consent import parse_consent_notice
from .generated.types import ConsentNoticeParams
from .live import LiveNotification, parse_live_notification
from .session import DeferredSession, Session, _normalize_skill_ref
from .streaming import (
    RPC_STDOUT_LIMIT_BYTES,
    EventStream,
    EventSubscription,
    _StderrTail,
    _StdoutDispatcher,
)
from .tools import ToolRegistry
from .types import (
    AttributedEvent,
    BlobPayload,
    Capability,
    ConfigEnvelope,
    ContentBlock,
    ContentInput,
    DeletedMobProfile,
    EventEnvelope,
    ExternalEventOutcome,
    ExtractionError,
    ForkAuthoredCacheBreakpoint,
    ForkCacheBreakpointBoundary,
    ForkCacheInheritance,
    ForkCacheInheritanceAvailable,
    ForkCacheInheritanceUnavailable,
    ForkCacheInheritanceUnavailableReason,
    ForkCacheLoweredRequestEncoding,
    ForkCacheLoweredRequestProvenance,
    ForkCacheProvider,
    ForkCacheTtl,
    ForkCacheTtlUnknown,
    ForkInstructionPolicy,
    ForkPoint,
    HelpExecutionMode,
    InstructionActivationAbsent,
    InstructionActivationEffective,
    InstructionActivationExpectation,
    InstructionActivationIdentity,
    InstructionActivationKeyState,
    InstructionActivationProjectionWitness,
    InstructionActivationReadPage,
    InstructionActivationReceipt,
    InstructionActivationRecord,
    InstructionActivationRequest,
    InstructionRevisionRef,
    McpLiveOpResponse,
    MobControlScope,
    MobEventsResult,
    MobGrantRecord,
    MobMemberLiveTransport,
    MobProfile,
    ModelsCatalogResponse,
    PeerCorrelationId,
    PeerId,
    ReadyWorkFilter,
    ResolvedModelCapabilities,
    RunResult,
    ScheduleListResult,
    ScheduleOccurrenceRecord,
    ScheduleOccurrencesResult,
    ScheduleRecord,
    ScheduleToolsResult,
    SchemaWarning,
    SessionAssistantBlock,
    SessionContentBlock,
    SessionContentInput,
    SessionDetails,
    SessionForkResult,
    SessionHistory,
    SessionMessage,
    SessionSummary,
    SessionToolResult,
    SessionTranscriptRevision,
    SessionTranscriptRevisionEntry,
    SessionTranscriptRevisionList,
    SessionTranscriptRewriteResult,
    SkillQuarantineDiagnostic,
    SkillRef,
    SkillResolutionFailure,
    SkillRuntimeDiagnostics,
    SourceHealthSnapshot,
    StoredMobProfile,
    SystemPromptOverride,
    SystemPromptUpdateResult,
    SystemPromptVersionIdentity,
    TranscriptEditRunningBehavior,
    TranscriptReplacement,
    TranscriptRewriteInputMessage,
    TranscriptRewriteReason,
    TranscriptRewriteSelection,
    TranscriptUserRole,
    TurnAuthBindingOverride,
    WorkGraphEvent,
    WorkGraphEventFilter,
    WorkGraphFeedPage,
    WorkGraphIdParams,
    WorkGraphSnapshot,
    WorkGraphSnapshotFilter,
    WorkItem,
    WorkItemFilter,
    WorkOrderFilter,
    WorkOrderIdParams,
    WorkOrderRead,
    WorkOrdersResult,
    WorkRegisterCitation,
    WorkRegisterCiteParams,
    WorkRegisterInput,
    WorkRegisterInputParams,
    WorkRegisterOutcome,
    WorkRegisterReadback,
    WorkRegisterReadParams,
)
from .work_orders import parse_work_order, parse_work_orders_result
from .work_register import (
    check_work_register_input,
    parse_work_register_citation,
    parse_work_register_outcome,
    parse_work_register_readback,
)

_logger = logging.getLogger(__name__)

# Grace period between SIGTERM and SIGKILL when closing the rkat-rpc child,
# and again between SIGKILL and giving up on reaping it.
CHILD_EXIT_TIMEOUT_SECS = 5.0

# How long a child that exited by itself gets for its stdout to close before
# its exit is settled anyway.
CHILD_EXIT_PIPE_GRACE_SECS = 1.0


class _ExitWatchingStreamProtocol(asyncio.subprocess.SubprocessStreamProtocol):
    """The stream protocol of ``asyncio.create_subprocess_exec``, plus an
    event set as soon as the child exits.

    ``Process.wait()`` on Python 3.11 and 3.12, and on 3.13 and 3.14 before
    the fix for CPython issue 119710, also waits for the child's pipes to
    close, and a descendant that inherited them can keep them open long
    after the child is gone.
    """

    def __init__(self, limit: int, loop: asyncio.AbstractEventLoop) -> None:
        super().__init__(limit=limit, loop=loop)
        self.exited = asyncio.Event()

    def process_exited(self) -> None:
        super().process_exited()
        self.exited.set()


async def _spawn_child(
    program: str, *args: str, limit: int
) -> tuple[asyncio.subprocess.Process, asyncio.SubprocessTransport, asyncio.Event]:
    """``asyncio.create_subprocess_exec`` with piped stdio, returning the
    transport and an event set when the child exits as well."""
    loop = asyncio.get_running_loop()
    transport, protocol = await loop.subprocess_exec(
        lambda: _ExitWatchingStreamProtocol(limit=limit, loop=loop),
        program,
        *args,
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    return asyncio.subprocess.Process(transport, protocol, loop), transport, protocol.exited


async def _terminate_child(
    process: asyncio.subprocess.Process, exited: asyncio.Event | None = None
) -> None:
    """Stop a child process, treating one that already exited as stopped.

    ``returncode`` is checked first so a reaped child gets no signal at all.
    A child that exited but has not been reaped yet, or whose transport was
    closed by asyncio after exit, raises ``ProcessLookupError`` from
    ``terminate()``/``kill()``; that is the same "already gone" outcome, not
    a failure. ``wait()`` on an exited child returns at once. ``exited``, the
    event from ``_spawn_child``, is waited on instead of ``wait()`` when
    given, so a descendant holding the child's pipes cannot delay it.
    """

    async def wait_exited() -> bool:
        waiter = exited.wait() if exited is not None else process.wait()
        try:
            await asyncio.wait_for(waiter, timeout=CHILD_EXIT_TIMEOUT_SECS)
            return True
        except asyncio.TimeoutError:
            return False

    if process.returncode is None:
        try:
            process.terminate()
        except ProcessLookupError:
            pass
    if await wait_exited():
        return
    try:
        process.kill()
    except ProcessLookupError:
        return
    await wait_exited()

_MEERKAT_REPO = ("lukacf", "meerkat")
_MEERKAT_BINARY = "rkat-rpc"
_MEERKAT_BINARY_CACHE_ROOT = (
    Path.home() / ".cache" / "meerkat" / "bin" / _MEERKAT_BINARY
)
# A GitHub release download redirects once, to its asset host.
_RELEASE_DOWNLOAD_MAX_REDIRECTS = 5
# The rkat-rpc release archives are about 100 MB; a far larger body is not one.
_RKAT_RPC_ARCHIVE_MAX_BYTES = 256 * 1024 * 1024
# The binary inside is about 400 MB; the reader stops at this size.
_RKAT_RPC_BINARY_MAX_BYTES = 1024 * 1024 * 1024
# The download goes to disk in pieces of this size; it is never held whole.
_RKAT_RPC_DOWNLOAD_PIECE_BYTES = 64 * 1024
# The Linux release binaries are built against this glibc (see the deploying
# guide, "Linux glibc floor"); no musl target is published.
_RKAT_RPC_GLIBC_FLOOR = (2, 31)


class _HttpsOnlyRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Follow a release download's redirects only to https URLs."""

    max_redirections = _RELEASE_DOWNLOAD_MAX_REDIRECTS

    def redirect_request(
        self,
        req: urllib.request.Request,
        fp: IO[bytes],
        code: int,
        msg: str,
        headers: http.client.HTTPMessage,
        newurl: str,
    ) -> urllib.request.Request | None:
        if urllib.parse.urlsplit(newurl).scheme != "https":
            fp.close()
            raise MeerkatError(
                "BINARY_DOWNLOAD_FAILED",
                f"Refusing to follow a redirect to a non-HTTPS URL while downloading "
                f"{_MEERKAT_BINARY}: {newurl}",
            )
        return super().redirect_request(req, fp, code, msg, headers, newurl)


@dataclass(frozen=True)
class _RkatRpcRelease:
    """One target's release archive and the digests this package pins for it."""

    artifact: str
    url: str
    archive_ext: str
    binary_name: str
    archive_sha256: str
    binary_sha256: str


# The first server contract that keeps a caller idempotency key. An older
# server ignores the field on session/external_event and admits the call
# unkeyed, so the SDK refuses to send a key to it.
_CALLER_IDEMPOTENCY_KEY_MIN_CONTRACT = (0, 9, 5)

# The first server contract that takes `session_events` on the requests that
# start a turn. An older server refuses the field on turn/start, so the SDK
# sends it only to a server that reports this contract or later.
_TURN_SESSION_EVENTS_OPT_OUT_MIN_CONTRACT = (0, 9, 5)

# The first server contract that takes `grant_gated_tools` on session/create.
# An older server, released 0.9.8 included, ignores the field and builds the
# session with the gated tools ungated, so the SDK refuses to send a gate to it.
_GRANT_GATED_TOOLS_MIN_CONTRACT = (0, 9, 9)

# The first server contract that takes the provider-neutral `reasoning_effort`
# parameter: the release that carries the option. An older server ignores it
# on session/create (the session then runs with no level, silently) and
# refuses it on turn/start and mob/turn_start, so the SDK refuses to send it
# to such a server. This is the one place the SDK names that release: the
# gate and every doc string refer to this constant, and if the option's
# release moves, this constant moves with it.
_REASONING_EFFORT_MIN_CONTRACT = (0, 9, 15)


@contextmanager
def _decision_method_served(method: str) -> Iterator[None]:
    """Raise an older server's method not found as an error naming ``method``.

    The ``decision/*`` methods need a 0.9.11 or newer server. The SDK sets no
    contract floor for them: an older server answers method not found
    (``-32601``), which already fails closed, in words that need not name the
    method.
    """
    try:
        yield
    except MeerkatError as error:
        if error.code != "-32601":
            raise
        raise MeerkatError(
            error.code,
            f"{method} needs a Meerkat 0.9.11 or newer server: {error.message}",
            error.details,
        ) from error


def _contract_parts(version: str) -> tuple[int, ...] | None:
    core = version.split("-", 1)[0].split("+", 1)[0]
    try:
        return tuple(int(part) for part in core.split("."))
    except ValueError:
        return None


def _is_sha256_hex(value: object) -> bool:
    return (
        isinstance(value, str)
        and len(value) == 64
        and all(char in "0123456789abcdef" for char in value)
    )


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _archive_too_large(url: str) -> MeerkatError:
    return MeerkatError(
        "BINARY_DOWNLOAD_TOO_LARGE",
        f"Refusing to download {url}: it is larger than "
        f"{_RKAT_RPC_ARCHIVE_MAX_BYTES // (1024 * 1024)} MiB, far above any "
        f"{_MEERKAT_BINARY} release archive.",
    )


def _archive_refused(
    release: _RkatRpcRelease, error: _release_archive.ReleaseArchiveError
) -> MeerkatError:
    return MeerkatError(
        "BINARY_DOWNLOAD_FAILED",
        f"{release.artifact} is not an archive this SDK installs "
        f"'{release.binary_name}' from: {error}. Nothing was installed.",
    )


def _binary_not_written(
    release: _RkatRpcRelease, error: _release_archive.ReleaseBinaryWriteError
) -> MeerkatError:
    # The archive matched its pin and was being read: what failed is the
    # write, usually a disk that filled.
    return MeerkatError(
        "BINARY_DOWNLOAD_FAILED",
        f"The '{release.binary_name}' in {release.artifact} could not be written "
        f"to {error.destination}: {error.error}. Nothing was installed.",
    )


@contextmanager
def _staged_download(url: str, destination: Path) -> Iterator[Callable[[bytes], None]]:
    """Yield the writer of a download's staging file.

    What the file refuses (it cannot be opened, the disk is full, it cannot be
    closed) is the host's fault and not the connection's, so it is reported as
    such, with the place: ``MeerkatError`` is no ``OSError``, and passes the
    handler that turns a transport fault into a failed download.
    """

    def not_written(error: OSError) -> MeerkatError:
        return MeerkatError(
            "BINARY_DOWNLOAD_FAILED",
            f"The download of {url} could not be written to {destination}: "
            f"{error}. Nothing was installed.",
        )

    try:
        out = destination.open("wb")
    except OSError as error:
        raise not_written(error) from error

    def write(piece: bytes) -> None:
        try:
            out.write(piece)
        except OSError as error:
            raise not_written(error) from error

    try:
        yield write
    except BaseException:
        # What ended the download says more than a failed close.
        try:
            out.close()
        except OSError:
            pass
        raise
    try:
        out.close()
    except OSError as error:
        raise not_written(error) from error


def _remove_staging(staging: Path) -> None:
    """Remove a staging directory; never fail an install over it.

    On Windows another program (a scanner, an indexer) can hold a file that
    was just written for a moment, so the removal is tried three times. A
    directory that still cannot be removed is left where it is, with a
    warning that names it: a verified binary that is already in place stays
    installed, and a refusal on its way out is not replaced.
    """
    error: OSError | None = None
    for attempt in range(3):
        if attempt:
            time.sleep(0.1)
        try:
            shutil.rmtree(staging)
            return
        except FileNotFoundError:
            return
        except OSError as exc:
            error = exc
    _logger.warning(
        "Could not remove the staging directory %s (%s). It holds a downloaded "
        "%s release archive and can be deleted.",
        staging,
        error,
        _MEERKAT_BINARY,
    )


def _libc_unsupported(found: str) -> MeerkatError:
    floor = ".".join(str(part) for part in _RKAT_RPC_GLIBC_FLOOR)
    # The SDK runs only a binary of its own version, so the advice names it.
    return MeerkatError(
        "UNSUPPORTED_PLATFORM",
        f"The {_MEERKAT_BINARY} release binary for Linux needs glibc {floor} or "
        f"newer, and this host has {found}, so it was not downloaded. Build "
        f"{_MEERKAT_BINARY} on this host (cargo install meerkat-rpc --version "
        f"{CONTRACT_VERSION}) or use an "
        f"image with glibc {floor} or newer (for example debian:bookworm-slim), "
        f"then put {_MEERKAT_BINARY} on PATH or set MEERKAT_BIN_PATH or rkat_path "
        "to it.",
    )


_MOB_SPAWN_MANY_FAILURE_CAUSES = {
    "profile_not_found",
    "member_not_found",
    "member_already_exists",
    "not_externally_addressable",
    "invalid_transition",
    "wiring_error",
    "bridge_command_rejected",
    "member_restore_failed",
    "kickoff_wait_timed_out",
    "ready_wait_timed_out",
    "definition_error",
    "flow_not_found",
    "flow_failed",
    "run_not_found",
    "run_canceled",
    "flow_turn_timed_out",
    "frame_depth_limit_exceeded",
    "frame_atomic_persistence_unavailable",
    "spec_revision_conflict",
    "schema_validation",
    "insufficient_targets",
    "topology_violation",
    "bridge_delivery_rejected",
    "supervisor_escalation",
    "unsupported_for_mode",
    "missing_member_capability",
    "reset_barrier",
    "storage_error",
    "session_error",
    "comms_error",
    "callback_pending",
    "stale_fence_token",
    "stale_event_cursor",
    "work_not_found",
    "internal",
}

_MOB_CONTROL_SCOPES = frozenset(
    {
        "list",
        "read_history",
        "subscribe_events",
        "send_command",
        "cancel",
        "retire",
        "wire_topology",
        "live",
        "admin_host",
        "admin_grants",
    }
)

RenderClass = Literal[
    "user_prompt",
    "peer_message",
    "peer_request",
    "peer_response",
    "external_event",
    "flow_step",
    "continuation",
    "system_notice",
    "tool_scope_notice",
    "ops_progress",
]
RenderSalience = Literal["background", "normal", "important", "urgent"]
RenderMetadata = TypedDict(
    "RenderMetadata",
    {"class": RenderClass, "salience": NotRequired[RenderSalience]},
)


def _forward_turn_build_settings(
    params: StartTurnParams,
    max_tokens: int | None,
    output_schema: dict[str, Any] | None,
    structured_output_retries: int | None,
) -> None:
    """Keep legacy options on the wire so the server can refuse each by name."""
    wire = cast(dict[str, Any], params)
    if max_tokens is not None:
        wire["max_tokens"] = max_tokens
    if output_schema is not None:
        wire["output_schema"] = output_schema
    if structured_output_retries is not None:
        wire["structured_output_retries"] = structured_output_retries


def _wire_value(value: Any) -> Any:
    if is_dataclass(value):
        converted: dict[str, Any] = {}
        for field in fields(value):
            item = getattr(value, field.name)
            if item is not None:
                converted[field.name] = _wire_value(item)
        return converted
    if isinstance(value, dict):
        return {key: _wire_value(item) for key, item in value.items()}
    if isinstance(value, list):
        return [_wire_value(item) for item in value]
    return value


def _mcp_auth_target(
    server_name: str, server_url: str, oauth_account: str | None
) -> dict[str, Any]:
    target: dict[str, Any] = {"server_name": server_name, "server_url": server_url}
    if oauth_account is not None:
        target["oauth_account"] = oauth_account
    return target


def _wire_params(value: Any) -> dict[str, Any]:
    converted = _wire_value(value)
    return converted if isinstance(converted, dict) else dict(converted)


_SCHEDULE_OVERDUE_CHOICES = ("each", "latest_only")
# The reference kinds a write may name, each with its one member.
_SCHEDULE_WAKE_REFERENCE_MEMBERS = {"work_item": "id", "file": "path"}


def _schedule_write_params(value: Any, method: str) -> dict[str, Any]:
    """The params of a schedule write.

    ``overdue`` and ``read_at_wake`` are closed on a write: an answer may
    carry a choice or a reference kind a later release added and this SDK
    reads it as it came, but it never sends one it does not know.
    ``condition`` and ``successor`` are a string, or ``None`` on an update
    to remove them.
    """
    params = _wire_params(value)
    overdue = params.get("overdue")
    if overdue is not None and overdue not in _SCHEDULE_OVERDUE_CHOICES:
        raise MeerkatError(
            "INVALID_ARGS",
            f"{method}: overdue must be 'each' or 'latest_only'",
        )
    read_at_wake = params.get("read_at_wake")
    if read_at_wake is not None:
        if not isinstance(read_at_wake, list):
            raise MeerkatError(
                "INVALID_ARGS",
                f"{method}: read_at_wake must be a list of references",
            )
        for reference in read_at_wake:
            member = (
                _SCHEDULE_WAKE_REFERENCE_MEMBERS.get(reference.get("kind"))
                if isinstance(reference, dict)
                else None
            )
            if (
                member is None
                or not isinstance(reference.get(member), str)
                or set(reference) != {"kind", member}
            ):
                raise MeerkatError(
                    "INVALID_ARGS",
                    f"{method}: a read_at_wake reference is "
                    "{'kind': 'work_item', 'id': ...} or "
                    "{'kind': 'file', 'path': ...}",
                )
    for name in ("condition", "successor"):
        member_value = params.get(name)
        if member_value is not None and not isinstance(member_value, str):
            raise MeerkatError("INVALID_ARGS", f"{method}: {name} must be a string")
    return params


def _normalize_mob_wire_members_batch_edge(
    edge: MobWireMembersBatchEdgeInput,
) -> dict[str, str]:
    raw = _wire_value(edge)
    if isinstance(raw, dict):
        a = raw.get("a")
        b = raw.get("b")
    elif isinstance(raw, (list, tuple)) and len(raw) == 2:
        a, b = raw
    else:
        raise MeerkatError(
            "INVALID_ARGS",
            "mob/wire_members_batch edges must be (a, b) pairs or {'a', 'b'} objects",
        )
    if not isinstance(a, str) or not a or not isinstance(b, str) or not b:
        raise MeerkatError(
            "INVALID_ARGS",
            "mob/wire_members_batch edge endpoints must be non-empty strings",
        )
    return {"a": a, "b": b}


def _parse_mob_wire_members_batch_edge(
    raw: Any, context: str
) -> MobWireMembersBatchEdge:
    if not isinstance(raw, dict):
        raise MeerkatError("INVALID_RESPONSE", f"{context}: edge must be an object")
    a = raw.get("a")
    b = raw.get("b")
    if not isinstance(a, str) or not a or not isinstance(b, str) or not b:
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: edge endpoints must be non-empty strings",
        )
    return MobWireMembersBatchEdge(a=a, b=b)


def _parse_mob_wire_members_batch_report(
    raw: dict[str, Any],
) -> MobWireMembersBatchResult:
    context = "Invalid mob/wire_members_batch response"
    requested = raw.get("requested")
    if not isinstance(requested, int) or isinstance(requested, bool) or requested < 0:
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: requested must be a non-negative integer",
        )
    wired_raw = raw.get("wired")
    already_wired_raw = raw.get("already_wired")
    if not isinstance(wired_raw, list):
        raise MeerkatError("INVALID_RESPONSE", f"{context}: wired must be a list")
    if not isinstance(already_wired_raw, list):
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: already_wired must be a list",
        )
    return MobWireMembersBatchResult(
        requested=requested,
        wired=[_parse_mob_wire_members_batch_edge(edge, context) for edge in wired_raw],
        already_wired=[
            _parse_mob_wire_members_batch_edge(edge, context)
            for edge in already_wired_raw
        ],
    )


def _skill_keys_to_wire(refs: list[SkillRef] | None) -> list[dict[str, str]] | None:
    """Convert SkillKey-like refs to the bare SkillKey wire format."""
    if refs is None:
        return None
    return [
        {
            "source_uuid": _normalize_skill_ref(r).source_uuid,
            "skill_name": _normalize_skill_ref(r).skill_name,
        }
        for r in refs
    ]


def _skill_refs_to_wire(refs: list[SkillRef] | None) -> list[WireSkillRef] | None:
    """Convert SkillRef values to the tagged wire format for skill_refs."""
    keys = _skill_keys_to_wire(refs)
    if keys is None:
        return None
    return [
        {
            "kind": "structured",
            "source_uuid": key["source_uuid"],
            "skill_name": key["skill_name"],
        }
        for key in keys
    ]



def _literal_values(literal_type: Any) -> frozenset[Any]:
    """Every value a generated literal domain admits.

    A generated domain may be a single ``Literal`` or a union of ``Literal``
    members (a schema ``oneOf`` of enums and constants). ``get_args`` on a
    union yields the member types, not their values, so members are
    flattened recursively. Non-literal members (such as ``None``) add no
    values.
    """
    if get_origin(literal_type) is Literal:
        return frozenset(get_args(literal_type))
    values: set[Any] = set()
    for member in get_args(literal_type):
        values |= _literal_values(member)
    return frozenset(values)


# The vocabularies the history validators accept for system notices and user
# rows. They are written out so the validators read as the contract, and
# tests/test_system_notice_vocabulary.py holds each equal to the generated
# vocabulary (SystemNoticeKind, the type tags of SystemNoticeBlock,
# SystemNoticeDirection, the kind tags of WireTranscriptSource, WireStopReason,
# TranscriptUserRole), so a value Core adds fails that test until it is added
# here.
_SYSTEM_NOTICE_KINDS: frozenset[str] = frozenset({
    "generic",
    "comms",
    "external_event",
    "mcp_pending",
    "mcp",
    "background_job",
    "tool_scope",
    "tool_scope_warning",
    "auth_reauth_required",
    "tool_process_recovery",
})
_SYSTEM_NOTICE_BLOCK_TYPES: frozenset[str] = frozenset({
    "comms",
    "external_event",
    "tool_config",
    "mcp",
    "background_job",
    "auth",
    "runtime_notice",
    "tool_process_interrupted",
    "fork_boundary",
    "unknown",
})
_SYSTEM_NOTICE_DIRECTIONS: frozenset[str] = frozenset({"incoming", "outgoing", "internal"})
_TRANSCRIPT_SOURCE_KINDS: frozenset[str] = frozenset({"spoken", "spoken_unmeasured", "unknown"})
_WIRE_STOP_REASONS: frozenset[str] = frozenset({
    "end_turn",
    "tool_use",
    "max_tokens",
    "stop_sequence",
    "content_filter",
    "cancelled",
    "refusal",
    "pause_turn",
    "context_window_exceeded",
})
_TRANSCRIPT_USER_ROLES: frozenset[str] = frozenset({
    "conversational",
    "compaction_summary",
    "injected_context",
})


# `delivery` on every peer `comms/send` receipt is the generated
# `PeerDeliveryOutcome`: a unit variant name, or `durably_resolved` carrying a
# `PeerIngressTerminalOutcomeKind`.
_PEER_DELIVERY_UNIT_OUTCOMES = _literal_values(PeerDeliveryOutcome)
_PEER_INGRESS_TERMINAL_OUTCOMES = _literal_values(PeerIngressTerminalOutcomeKind)


WorkRegisterTransport = Callable[
    [
        Literal[
            "workgraph/register/read", "workgraph/register/input", "workgraph/register/cite"
        ],
        dict[str, Any],
    ],
    Awaitable[Any],
]


class _WorkRegisterMethods:
    """Both clients use identical request and response checks."""

    _request: Callable[..., Awaitable[Any]]

    async def submit_workgraph_register_input(
        self, *, input_key: str, input: WorkRegisterInput
    ) -> WorkRegisterOutcome:
        """Submit one keyed register step for the party bound by the host.

        For writes use ``MeerkatClient.for_work_register`` with a participant
        connection. The stock stdio server refuses writes with ``actor_required``.

        Use the responsibility's current ``expected_version`` for every step
        except ``open``. Retry an uncertain write with the same key and input.
        ``committed`` and ``replayed`` carry the original receipt. A ``conflict``
        reports the step already using that key. For a refused call, inspect
        :func:`meerkat.work_register_refusal` on the raised error.
        """
        params = _wire_params(WorkRegisterInputParams(input_key=input_key, input=input))
        check_work_register_input(input_key, params.get("input"))
        raw = await self._request("workgraph/register/input", params)
        return parse_work_register_outcome(raw, input_key, params["input"])

    async def read_workgraph_register(
        self,
        *,
        responsibility_id: str | None = None,
        work_id: str | None = None,
    ) -> WorkRegisterReadback:
        """Read one responsibility of the responsibility register, as the
        party the host bound takes part in it.

        Name the responsibility by its id or by the work item it stands
        for: exactly one of ``responsibility_id`` and ``work_id``
        (``ValueError`` otherwise, and nothing is sent). The readback is the
        whole of what stands: the responsibility with its parties, the role
        the reader has (``reader_role``), what was delegated, every
        operative ruling with its exceptions, the proposals and the history
        of superseded, lapsed, revoked, spent and soft-deleted rulings.

        The RPC makes both register reads for the party the
        HOST bound on the server; no request names the party. It is served
        where a host binds one: a plain ``rkat-rpc`` binds none and refuses
        ``actor_required``. A responsibility the party takes no part in is
        refused ``responsibility_not_found``, exactly as one that does not
        exist. :func:`meerkat.work_register_refusal` reads the typed refusal
        from the raised :class:`MeerkatError`. The register is unstable: its
        names and shapes may change in any release.

        The roles, the states, a ruling's verdict and each party's ``kind``
        are closed: a value this SDK does not know fails the read
        (``INVALID_RESPONSE``). The source of a decision grant is kept as
        the server sent it.
        """
        if (responsibility_id is None) == (work_id is None):
            raise ValueError(
                "exactly one of responsibility_id or work_id must be provided"
            )
        params = WorkRegisterReadParams(
            responsibility_id=responsibility_id, work_id=work_id
        )
        raw = await self._request("workgraph/register/read", _wire_params(params))
        return parse_work_register_readback(raw)

    async def cite_workgraph_instruction(
        self,
        *,
        responsibility_id: str,
        proposal_id: str,
        ruling_id: str,
        work_id: str,
        topic: str,
        namespace: str,
        key: str,
    ) -> WorkRegisterCitation:
        """Recheck approved operator words with the host's current source.

        The server must bind a participating principal and a source owner.
        This snapshot conveys no permission. Recheck before relying on it.
        """
        params = WorkRegisterCiteParams(
            responsibility_id=responsibility_id,
            proposal_id=proposal_id,
            ruling_id=ruling_id,
            work_id=work_id,
            topic=topic,
            namespace=namespace,
            key=key,
        )
        raw = await self._request("workgraph/register/cite", _wire_params(params))
        return parse_work_register_citation(raw, params)


class WorkRegisterClient(_WorkRegisterMethods):
    """Three register operations on an authenticated, host-owned connection.

    The transport accepts a method and JSON-compatible parameters. It returns
    the JSON-RPC result or raises MeerkatError with the server's error data
    in details. The caller owns authentication, framing and connection lifetime.
    """

    def __init__(self, request: WorkRegisterTransport) -> None:
        if not callable(request):
            raise TypeError("a register transport is required")
        self._request = request


class MeerkatClient(_WorkRegisterMethods):
    """Async client that manages a Meerkat agent runtime via rkat-rpc.

    Use as an async context manager for automatic cleanup::

        async with MeerkatClient() as client:
            session = await client.create_session("Hello!")

    Or manage the lifecycle explicitly::

        client = MeerkatClient()
        await client.connect()
        ...
        await client.close()
    """

    _request: RpcRequest

    def __init__(self, rkat_path: str = "rkat-rpc"):
        self._rkat_path = rkat_path
        self._legacy_rpc_subcommand = False
        self._process: asyncio.subprocess.Process | None = None
        self._child_transport: asyncio.SubprocessTransport | None = None
        self._child_exited: asyncio.Event | None = None
        self._child_exit_watch: asyncio.Task[None] | None = None
        self._request_id = 0
        self._capabilities: list[Capability] | None = None
        self._methods: set[str] = set()
        self._server_contract_version = ""
        self._dispatcher: _StdoutDispatcher | None = None
        self._stderr_tail: _StderrTail | None = None
        self._tool_registry = ToolRegistry()
        self._tool_registration_errors: dict[str, MeerkatError] = {}
        self._live_notification_listeners: list[Callable[[LiveNotification], None]] = []
        self._consent_notice_listeners: list[Callable[[ConsentNoticeParams], None]] = []
        self._request = cast(RpcRequest, self._request_impl)

    @staticmethod
    def for_work_register(request: WorkRegisterTransport) -> WorkRegisterClient:
        """Use an existing host connection without starting a stdio process.

        The server must bind a participant to the connection for writes.
        Supplying a transport grants no authority.
        """
        return WorkRegisterClient(request)

    # -- Tool registration -------------------------------------------------

    def tool(
        self,
        name: str,
        *,
        description: str = "",
        input_schema: dict[str, Any] | None = None,
    ) -> Any:
        """Decorator to register a callback tool handler.

        Example::

            @client.tool("search", description="Search the web")
            async def handle_search(arguments: dict) -> str:
                return f"Results for {arguments.get('q', '')}"

        A handler that declares a ``dedupe_key`` parameter also receives the
        call's :class:`ToolCallDedupeKey` (``None`` when the call has none). A
        resumed run that dispatches the same call again sends the same key.

        A handler that declares a ``requester`` parameter receives the
        :class:`ToolCallRequester` of the run the call serves (``None`` when
        the run has none). The runtime sets it, never the arguments, so a tool
        that acts in one person's name can refuse every other requester::

            @client.tool("read_mail", description="Read the owner's mail")
            async def read_mail(arguments: dict, requester=None) -> str:
                if requester is None or requester.direct_principal != OWNER:
                    raise PermissionError("this mailbox serves its owner only")
                ...
        """

        def decorator(fn: Any) -> Any:
            self._tool_registry.register(
                name,
                fn,
                description=description,
                input_schema=input_schema,
            )
            # If already connected, register the new tool with the server immediately.
            if self._process and self._process.stdin:
                asyncio.ensure_future(
                    self._register_tool_with_server(name, description, input_schema)
                )
            return fn

        return decorator

    async def _register_tool_with_server(
        self,
        name: str,
        description: str,
        input_schema: dict[str, Any] | None,
    ) -> None:
        """Register a single tool with the server post-connect.

        Benign shutdown/disconnect faults return quietly (the local registry
        still holds the definition and the next ``connect()`` re-sends it);
        genuine server rejection / protocol faults are logged, recorded as
        programmatically-distinguishable state, and re-raised.
        """
        try:
            params = ToolsRegisterParams(
                tools=[
                    CallbackToolDefinition(
                        name=name,
                        description=description or f"Tool: {name}",
                        input_schema=input_schema or {"type": "object"},
                    )
                ]
            )
            result: ToolsRegisterResult | dict[str, Any] = await self._request(
                "tools/register",
                _wire_value(params),
            )
            if isinstance(result, ToolsRegisterResult):  # pragma: no cover - typing aid
                _ = result.registered
            else:
                _ = result.get("registered")
        except MeerkatError as exc:
            # Clean shutdown / disconnect is genuinely benign — the registry
            # already holds the definition and a future connect() will re-send it.
            if exc.code in ("CLIENT_CLOSED", "CONNECTION_CLOSED", "NOT_CONNECTED"):
                return
            # Server rejection / protocol error is a real fault. We are on a
            # detached task (asyncio.ensure_future), so re-raising is invisible
            # to the sync decorator caller. Record the typed fault as
            # caller-inspectable state so the silent-never-registers failure is
            # programmatically distinguishable, then log and re-raise.
            self._tool_registration_errors[name] = exc
            _logger.error(
                "post-connect tool registration failed for %r: [%s] %s",
                name,
                exc.code,
                exc.message,
            )
            raise
        # Success: clear any stale fault recorded by a prior failed attempt so a
        # later re-registration that succeeds no longer reports an error.
        self._tool_registration_errors.pop(name, None)

    # -- Async context manager ---------------------------------------------

    async def __aenter__(self) -> MeerkatClient:
        await self.connect()
        return self

    async def __aexit__(self, *_exc: object) -> None:
        await self.close()

    # -- Connection --------------------------------------------------------

    async def connect(
        self,
        *,
        realm_id: str | None = None,
        instance_id: str | None = None,
        realm_backend: str | None = None,
        isolated: bool = False,
        state_root: str | None = None,
        context_root: str | None = None,
        user_config_root: str | None = None,
        live_ws: bool = False,
        live_webrtc: bool = False,
    ) -> MeerkatClient:
        """Start the rkat-rpc subprocess and perform handshake."""
        if realm_id and isolated:
            raise MeerkatError(
                "INVALID_ARGS", "realm_id and isolated cannot both be set"
            )

        resolved_path, use_legacy = await self._resolve_rkat_binary(self._rkat_path)
        self._rkat_path = resolved_path
        self._legacy_rpc_subcommand = use_legacy

        has_advanced_opts = any(
            [
                isolated,
                realm_id,
                instance_id,
                realm_backend,
                state_root,
                context_root,
                user_config_root,
                live_ws,
                live_webrtc,
            ]
        )
        if self._legacy_rpc_subcommand and has_advanced_opts:
            raise MeerkatError(
                "LEGACY_BINARY_UNSUPPORTED",
                "Realm/context options require the standalone rkat-rpc binary. "
                "Install rkat-rpc and retry.",
            )

        args = self._build_args(
            use_legacy,
            isolated=isolated,
            realm_id=realm_id,
            instance_id=instance_id,
            realm_backend=realm_backend,
            state_root=state_root,
            context_root=context_root,
            user_config_root=user_config_root,
            live_ws=live_ws,
            live_webrtc=live_webrtc,
        )

        self._process, self._child_transport, self._child_exited = await _spawn_child(
            self._rkat_path, *args, limit=RPC_STDOUT_LIMIT_BYTES
        )
        assert self._process.stdout is not None
        # Drain stderr for the child's whole lifetime: an unread pipe blocks a
        # chatty child once it fills, and the retained tail is what explains a
        # child that exits before (or during) the handshake.
        if self._process.stderr is not None:
            self._stderr_tail = _StderrTail(self._process.stderr)
            self._stderr_tail.start()
        self._dispatcher = _StdoutDispatcher(self._process.stdout)
        self._dispatcher.set_stderr_tail(self._stderr_tail)
        self._dispatcher.set_live_notification_sink(self._dispatch_live_notification)
        self._dispatcher.set_consent_notice_sink(self._dispatch_consent_notice)
        if self._process.stdin:
            self._dispatcher.set_stdin_writer(self._process.stdin)
        self._dispatcher.start()
        self._child_exit_watch = asyncio.get_running_loop().create_task(
            self._settle_child_exit(
                self._child_exited, self._child_transport, self._dispatcher
            )
        )

        # Failed context entry skips __aexit__. Release the new child here,
        # including when the caller cancels a pending handshake.
        child = self._process
        try:
            return await self._finish_connect()
        except BaseException:
            if self._process is child:
                if self._dispatcher and self._dispatcher.transport_fault is not None:
                    # Keep the terminal fault and stderr available to subsequent
                    # requests until close(), even if only stdout went away.
                    transport = self._child_transport
                    await _terminate_child(child, self._child_exited)
                    if transport is not None:
                        transport.close()
                else:
                    await self.close()
            raise

    async def _finish_connect(self) -> MeerkatClient:
        # `initialize` returns the generated `ServerCapabilities` contract.
        result: ServerCapabilities | dict[str, Any] = await self._request(
            "initialize", {}
        )
        if isinstance(result, ServerCapabilities):  # pragma: no cover - typing aid
            result = result.__dict__
        server_version = result.get("contract_version", "")
        self._server_contract_version = str(server_version)
        if not self._check_version_compatible(server_version, CONTRACT_VERSION):
            raise MeerkatError(
                "VERSION_MISMATCH",
                f"Server version {server_version} incompatible with SDK {CONTRACT_VERSION}",
            )
        self._methods = {str(method) for method in result.get("methods", [])}

        # `capabilities/get` returns the generated `CapabilitiesResponse`
        # contract; entries are validated field-wise below.
        caps_result: CapabilitiesResponse | dict[str, Any] = await self._request(
            "capabilities/get", {}
        )
        if isinstance(
            caps_result, CapabilitiesResponse
        ):  # pragma: no cover - typing aid
            caps_result = caps_result.__dict__
        context = "Invalid capabilities/get response"
        capabilities = self._require_present_list_field(
            caps_result, "capabilities", context
        )
        self._capabilities = []
        for c in capabilities:
            entry = self._require_dict(c, "capability", context)
            self._capabilities.append(
                Capability(
                    id=self._require_string_field(entry, "id", context),
                    description=self._require_string_field(
                        entry, "description", context
                    ),
                    status=self._parse_wire_capability_status(
                        entry.get("status"),
                        context,
                    ),
                )
            )

        # Register callback tools with the server if any were declared.
        if self._tool_registry:
            tools = [
                CallbackToolDefinition(
                    name=tool["name"],
                    description=tool["description"],
                    input_schema=tool["input_schema"],
                )
                for tool in self._tool_registry.definitions()
            ]
            params = ToolsRegisterParams(tools=tools)
            result: ToolsRegisterResult | dict[str, Any] = await self._request(
                "tools/register",
                _wire_value(params),
            )
            if isinstance(result, ToolsRegisterResult):  # pragma: no cover - typing aid
                _ = result.registered
            else:
                _ = result.get("registered")

        # Always install the tool handler so post-connect @client.tool()
        # registrations can serve callback requests.
        if self._dispatcher:
            self._dispatcher.set_tool_handler(self._tool_registry)

        return self

    async def close(self) -> None:
        """Terminate the rkat-rpc subprocess and release resources.

        A child that has already exited (a startup refusal, a crash, an
        operator kill) is already closed. ``close()`` usually runs from the
        caller's ``finally`` after the ``MeerkatError`` that explained the
        exit, so it must never raise ``ProcessLookupError`` over that error.
        """
        # Detach this connection before the first await. A retry can install
        # its own dispatcher and child while the old pipes are draining.
        watch, self._child_exit_watch = self._child_exit_watch, None
        dispatcher, self._dispatcher = self._dispatcher, None
        process, self._process = self._process, None
        transport, self._child_transport = self._child_transport, None
        exited, self._child_exited = self._child_exited, None
        stderr, self._stderr_tail = self._stderr_tail, None
        if watch is not None:
            watch.cancel()
            try:
                await watch
            except asyncio.CancelledError:
                pass
        if dispatcher:
            await dispatcher.stop()
        if process is not None:
            if process.stdin:
                process.stdin.close()
            await _terminate_child(process, exited)
        # Let go of the child's pipes: a descendant that inherited them can
        # keep them open after the child is gone.
        if transport is not None:
            transport.close()
        # Stop the stderr drain after the child is gone so it reads the pipe
        # to EOF while the child is still shutting down.
        if stderr:
            await stderr.stop()

    @staticmethod
    async def _settle_child_exit(
        exited: asyncio.Event,
        transport: asyncio.SubprocessTransport,
        dispatcher: _StdoutDispatcher,
    ) -> None:
        """Fail the waiters of a child that exits by itself.

        The read loop does that once the child's stdout reaches EOF, which
        normally follows the exit at once, with the whole stderr tail. A
        descendant that inherited the pipes can keep them open, so after a
        short grace this closes them, and the read loop ends the same way
        with the stderr read so far.
        """
        await exited.wait()
        if not await dispatcher.wait_read_loop_done(CHILD_EXIT_PIPE_GRACE_SECS):
            transport.close()

    # -- Auth (Phase 4c.11 wrapper over auth.* RPC methods) ---------------

    async def list_realms(self) -> list[dict[str, Any]]:
        """List realms in the active rkat config. Delegates to
        `realm/list`. Returns a list of `{realm_id, default_binding,
        backend_count, auth_profile_count, binding_count}`."""
        result = await self._request("realm/list", {})
        context = "Invalid realm/list response"
        payload = self._require_dict(result, "result", context)
        realms = self._require_present_list_field(payload, "realms", context)
        parsed: list[dict[str, Any]] = []
        for index, raw in enumerate(realms):
            realm_context = f"{context}: realms[{index}]"
            realm = self._require_dict(raw, f"realms[{index}]", context)
            self._require_string_field(realm, "realm_id", realm_context)
            self._optional_string_field(realm, "default_binding", realm_context)
            self._require_non_negative_integer_field(
                realm, "backend_count", realm_context
            )
            self._require_non_negative_integer_field(
                realm, "auth_profile_count", realm_context
            )
            self._require_non_negative_integer_field(
                realm, "binding_count", realm_context
            )
            parsed.append(dict(realm))
        return parsed

    async def get_realm(self, realm_id: str) -> dict[str, Any]:
        """Fetch one realm's full WireRealmConnectionSet. Delegates to
        `realm/get`."""
        return await self._request("realm/get", {"realm_id": realm_id})

    async def list_auth_profiles(self, realm_id: str) -> dict[str, Any]:
        """List auth profiles / backend profiles / bindings for one
        realm. Delegates to `auth/profile/list`."""
        return await self._request("auth/profile/list", {"realm_id": realm_id})

    async def get_auth_profile(
        self, realm_id: str, binding_id: str, profile_id: str | None = None
    ) -> dict[str, Any]:
        """Fetch a binding-scoped auth profile via `auth/profile/get`."""
        params: dict[str, Any] = {"realm_id": realm_id, "binding_id": binding_id}
        if profile_id is not None:
            params["profile_id"] = profile_id
        return await self._request("auth/profile/get", params)

    async def create_auth_profile(self, params: CreateProfileParams) -> dict[str, Any]:
        """Create binding-scoped credentials via `auth/profile/create`."""
        return await self._request("auth/profile/create", _wire_params(params))

    async def delete_auth_profile(
        self, realm_id: str, binding_id: str, profile_id: str | None = None
    ) -> None:
        """Clear a profile's persisted credentials via
        `auth/profile/delete`."""
        params: dict[str, Any] = {"realm_id": realm_id, "binding_id": binding_id}
        if profile_id is not None:
            params["profile_id"] = profile_id
        await self._request("auth/profile/delete", params)

    async def auth_login_start(
        self,
        provider: str,
        redirect_uri: str = "http://127.0.0.1:0/callback",
        *,
        realm_id: str,
        binding_id: str,
        profile_id: str | None = None,
    ) -> dict[str, Any]:
        """Start an OAuth authorization-code login via
        `auth/login/start`. Returns `{authorize_url, state}`; client directs
        user to the URL then calls `auth_login_complete` once the redirect
        carries a code."""
        params: dict[str, Any] = {
            "provider": provider,
            "realm_id": realm_id,
            "binding_id": binding_id,
            "redirect_uri": redirect_uri,
        }
        if profile_id is not None:
            params["profile_id"] = profile_id
        return await self._request("auth/login/start", params)

    async def auth_login_complete(
        self,
        provider: str,
        code: str,
        state: str,
        *,
        realm_id: str,
        binding_id: str,
        profile_id: str | None = None,
        redirect_uri: str = "http://127.0.0.1:0/callback",
    ) -> dict[str, Any]:
        """Exchange an authorization code for tokens via
        `auth/login/complete`. Tokens land in the server-side credential
        source for the resolved binding."""
        params: dict[str, Any] = {
            "provider": provider,
            "code": code,
            "state": state,
            "realm_id": realm_id,
            "binding_id": binding_id,
            "redirect_uri": redirect_uri,
        }
        if profile_id is not None:
            params["profile_id"] = profile_id
        return await self._request("auth/login/complete", params)

    async def auth_mcp_login_start(
        self,
        server_name: str,
        server_url: str,
        redirect_uri: str,
        *,
        oauth_account: str | None = None,
    ) -> dict[str, Any]:
        """Start host-driven OAuth for an MCP server via `auth/login/start`.

        Returns `{authorize_url, state, redirect_uri, mcp, disposition}`;
        `disposition` is `"joined"` when an attempt was already pending for the
        server (its URL and state are returned; no second attempt exists).
        `redirect_uri` is an http loopback URL you bind yourself, or the
        host's registered `https` callback base (`rkat-rpc
        --mcp-oauth-redirect-base`). On the base, the result's `redirect_uri`
        is this server's exact redirect under it (route it to your callback
        endpoint and pass it back unchanged), and the result adds
        `host_attempt_handle`, a secret you keep server-side with the
        ceremony (never in the browser, a URL, a model or a log), and
        `attempt_ref`, the public reference `auth_mcp_status` reports, which
        authorizes nothing. A joined start carries no handle. The authorize
        URL and state are host-channel data: open the URL in the user's own
        browser (not one an agent tool drives), and never pass these values
        to an agent, tool result, transcript or log. Finish with
        `auth_mcp_login_complete`, or retire the attempt with
        `auth_mcp_login_cancel`.
        """
        return await self._request(
            "auth/login/start",
            {
                "mcp": _mcp_auth_target(server_name, server_url, oauth_account),
                "redirect_uri": redirect_uri,
            },
        )

    async def auth_mcp_login_complete(
        self,
        server_name: str,
        server_url: str,
        *,
        code: str,
        state: str,
        redirect_uri: str,
        oauth_account: str | None = None,
        host_attempt_handle: str | None = None,
        iss: str | None = None,
    ) -> dict[str, Any]:
        """Complete host-driven MCP OAuth via `auth/login/complete` with the
        callback's `code` and `state`. Issuer, client and resource come from
        the admitted attempt. Returns a secret-free summary.

        For an attempt started on the host's registered `https` callback,
        pass the start result's `redirect_uri` (from your route
        configuration, never from the request) and its
        `host_attempt_handle`, after your callback endpoint authenticated
        the user's session; pass `iss` when the authorization server sent
        one. Without the handle the attempt is refused (`auth_error_detail`
        is `"remote_custody_required"`) and stays pending."""
        params: dict[str, Any] = {
            "mcp": _mcp_auth_target(server_name, server_url, oauth_account),
            "code": code,
            "state": state,
            "redirect_uri": redirect_uri,
        }
        if host_attempt_handle is not None:
            params["host_attempt_handle"] = host_attempt_handle
        if iss is not None:
            params["iss"] = iss
        return await self._request("auth/login/complete", params)

    async def auth_mcp_login_cancel(
        self,
        server_name: str,
        server_url: str,
        state: str,
        *,
        oauth_account: str | None = None,
    ) -> dict[str, Any]:
        """Retire a pending MCP OAuth attempt by its `state` via
        `auth/login/cancel` (for example after losing the loopback listener)."""
        return await self._request(
            "auth/login/cancel",
            {
                "mcp": _mcp_auth_target(server_name, server_url, oauth_account),
                "state": state,
            },
        )

    async def auth_mcp_login_cancel_by_attempt_ref(
        self,
        server_name: str,
        server_url: str,
        attempt_ref: str,
        *,
        oauth_account: str | None = None,
    ) -> dict[str, Any]:
        """Retire a pending MCP OAuth attempt by the non-secret `attempt.ref`
        that `auth_mcp_status` reports, via `auth/login/cancel`. For a host
        that no longer holds the attempt's `state`, for example after a
        restart."""
        return await self._request(
            "auth/login/cancel",
            {
                "mcp": _mcp_auth_target(server_name, server_url, oauth_account),
                "attempt_ref": attempt_ref,
            },
        )

    async def auth_mcp_status(
        self,
        server_name: str,
        server_url: str,
        *,
        oauth_account: str | None = None,
    ) -> dict[str, Any]:
        """Authorization status of an MCP server via `auth/status/get`:
        `{mcp, phase: "authorized" | "reauth_required" |
        "authorization_required", ...}`. A pending login attempt is reported
        as `attempt: {ref, phase: "pending", expires_at}`; the reference is
        not secret and carries no authorize URL or state."""
        return await self._request(
            "auth/status/get",
            {"mcp": _mcp_auth_target(server_name, server_url, oauth_account)},
        )

    async def auth_mcp_logout(
        self,
        server_name: str,
        server_url: str,
        *,
        oauth_account: str | None = None,
    ) -> dict[str, Any]:
        """Disconnect an MCP server via `auth/logout`: `{mcp, cleared}`.

        `server_name` and `server_url` name a server configured for this
        host; `oauth_account`, when given, must equal its configured
        account. Logout retires the login attempt pending for the server,
        removes its stored credential, and stops offering the server to
        this runtime's sessions until a later login. Nothing is revoked at
        the provider, and `cleared` is true even when no credential was
        stored."""
        return await self._request(
            "auth/logout",
            {"mcp": _mcp_auth_target(server_name, server_url, oauth_account)},
        )

    async def auth_connector_login_start(
        self,
        target: dict[str, Any],
        redirect_uri: str,
    ) -> dict[str, Any]:
        """Start host-driven connector OAuth via `auth/login/start`.

        `target` is `{slot: {realm_id, slot_id}, issuer, client, resource,
        scopes, strategy_id, account_selection}` where `account_selection` is
        `{"mode": "known", "account": ...}` or `{"mode": "discover"}`. A
        discover login binds the provider-verified account to the slot and
        publishes only into an empty slot. `redirect_uri` must be an http
        loopback URL you bind yourself. The authorize URL and state are
        host-channel data: never pass them to an agent, tool result,
        transcript or log. Finish with `auth_connector_login_complete`, or
        retire the attempt with `auth_connector_login_cancel`.
        """
        return await self._request(
            "auth/login/start",
            {"connector": target, "redirect_uri": redirect_uri},
        )

    async def auth_connector_login_complete(
        self,
        target: dict[str, Any],
        *,
        code: str,
        state: str,
        redirect_uri: str,
    ) -> dict[str, Any]:
        """Complete host-driven connector OAuth via `auth/login/complete`.
        `target` must equal the started target. Returns the slot, the
        provider-verified account and the scope evidence; no secrets."""
        return await self._request(
            "auth/login/complete",
            {
                "connector": target,
                "code": code,
                "state": state,
                "redirect_uri": redirect_uri,
            },
        )

    async def auth_connector_login_cancel(
        self,
        realm_id: str,
        slot_id: str,
        state: str,
    ) -> dict[str, Any]:
        """Retire a pending connector OAuth attempt by its `state` via
        `auth/login/cancel`."""
        return await self._request(
            "auth/login/cancel",
            {"connector": {"realm_id": realm_id, "slot_id": slot_id}, "state": state},
        )

    async def auth_connector_status(self, realm_id: str, slot_id: str) -> dict[str, Any]:
        """Status of a connector slot via `auth/status/get`: `{connector,
        phase, verified_account?, scopes, scope_evidence?, expires_at?,
        has_refresh_token}`. The slot is a storage address, never account
        proof; `verified_account` is the provider-verified subject."""
        return await self._request(
            "auth/status/get",
            {"connector": {"realm_id": realm_id, "slot_id": slot_id}},
        )

    async def auth_login_device_start(
        self,
        provider: str,
        *,
        realm_id: str,
        binding_id: str,
        profile_id: str | None = None,
    ) -> dict[str, Any]:
        """Start an OAuth device-code flow via
        `auth/login/device_start`. Returns the user_code to display +
        verification_uri + interval."""
        params = DeviceStartParams(
            binding_id=binding_id,
            provider=provider,
            realm_id=realm_id,
            profile_id=profile_id,
        )
        return await self._request("auth/login/device_start", _wire_params(params))

    async def auth_login_device_complete(
        self,
        provider: str,
        device_code: str,
        *,
        realm_id: str,
        binding_id: str,
        profile_id: str | None = None,
    ) -> dict[str, Any]:
        """Poll once for device-code completion via
        `auth/login/device_complete`. Returns `{state: "pending" |
        "slow_down" | "access_denied" | "expired" | "ready", ...}`."""
        params: dict[str, Any] = {
            "provider": provider,
            "device_code": device_code,
            "realm_id": realm_id,
            "binding_id": binding_id,
        }
        if profile_id is not None:
            params["profile_id"] = profile_id
        return await self._request("auth/login/device_complete", params)

    async def auth_provision_api_key(
        self,
        access_token: str,
        *,
        realm_id: str,
        binding_id: str,
        profile_id: str | None = None,
    ) -> dict[str, Any]:
        """Anthropic Console-OAuth → API key provisioning via
        `auth/login/provision_api_key` (plan §4b.5). The caller runs
        the Console-scope OAuth flow first; hands the resulting
        access_token here; the server POSTs to Anthropic's
        create_api_key endpoint and persists the returned key."""
        params: dict[str, Any] = {
            "access_token": access_token,
            "realm_id": realm_id,
            "binding_id": binding_id,
        }
        if profile_id is not None:
            params["profile_id"] = profile_id
        return await self._request("auth/login/provision_api_key", params)

    async def auth_status(
        self, realm_id: str, binding_id: str, profile_id: str | None = None
    ) -> dict[str, Any]:
        """Report persisted-credential status for a binding via
        `auth/status/get`."""
        params: dict[str, Any] = {"realm_id": realm_id, "binding_id": binding_id}
        if profile_id is not None:
            params["profile_id"] = profile_id
        return await self._request("auth/status/get", params)

    async def auth_logout(
        self, realm_id: str, binding_id: str, profile_id: str | None = None
    ) -> dict[str, Any]:
        """Revoke + delete a binding's persisted credentials via
        `auth/logout`."""
        params: dict[str, Any] = {"realm_id": realm_id, "binding_id": binding_id}
        if profile_id is not None:
            params["profile_id"] = profile_id
        return await self._request("auth/logout", params)

    # -- Session lifecycle -------------------------------------------------

    async def create_session(
        self,
        prompt: str | list[ContentBlock],
        *,
        injected_context: list[str | list[ContentBlock]] | None = None,
        transient_turn_context: str | None = None,
        model: str | None = None,
        provider: str | None = None,
        auth_binding: dict[str, str] | None = None,
        system_prompt: SystemPromptOverride | None = None,
        max_tokens: int | None = None,
        output_schema: dict[str, Any] | None = None,
        structured_output_retries: int | None = None,
        hooks_override: dict[str, Any] | None = None,
        enable_builtins: bool | None = None,
        enable_shell: bool | None = None,
        enable_memory: bool | None = None,
        enable_schedule: bool | None = None,
        enable_workgraph: bool | None = None,
        enable_mob: bool | None = None,
        enable_web_search: bool | None = None,
        keep_alive: bool | None = None,
        comms_name: str | None = None,
        peer_meta: dict[str, Any] | None = None,
        budget_limits: dict[str, Any] | None = None,
        provider_params: dict[str, Any] | None = None,
        reasoning_effort: ReasoningEffortLevel | None = None,
        preload_skills: list[SkillRef] | None = None,
        skill_refs: list[SkillRef] | None = None,
        labels: dict[str, str] | None = None,
        additional_instructions: list[str] | None = None,
        app_context: dict[str, Any] | None = None,
        shell_env: dict[str, str] | None = None,
        external_tools: list[dict[str, Any]] | None = None,
        grant_gated_tools: dict[str, list[str]] | None = None,
    ) -> Session:
        """Create a new session, run the first turn, and return a :class:`Session`.

        ``grant_gated_tools`` (``{"families": [...], "tools": [...]}``) gates
        built-in tool families and tool names: the session mounts them hidden
        and refuses them until :meth:`grant_tool` opens them. It is sent only
        to a server whose contract (0.9.9 or later) takes it.

        ``reasoning_effort`` is the session's provider-neutral reasoning
        effort level (``"none"``, ``"minimal"``, ``"low"``, ``"medium"``,
        ``"high"``, ``"xhigh"`` or ``"max"``). Meerkat checks it against the
        model on the route that serves the request and writes the provider's
        own field; a level the model or route does not accept is refused
        before any provider request (see
        :func:`meerkat.reasoning_effort_refusal`). It is sent only to a
        server whose contract carries the option
        (``_REASONING_EFFORT_MIN_CONTRACT`` in this module).

        Example::

            session = await client.create_session(
                "Summarise this project",
                model="claude-sonnet-5-5",
            )
            print(session.text)
        """
        self._require_grant_gate_support(grant_gated_tools)
        self._require_reasoning_effort_support(reasoning_effort)
        params = self._build_create_params(
            prompt=prompt,
            injected_context=injected_context,
            transient_turn_context=transient_turn_context,
            model=model,
            provider=provider,
            auth_binding=auth_binding,
            system_prompt=system_prompt,
            max_tokens=max_tokens,
            output_schema=output_schema,
            structured_output_retries=structured_output_retries,
            hooks_override=hooks_override,
            enable_builtins=enable_builtins,
            enable_shell=enable_shell,
            enable_memory=enable_memory,
            enable_schedule=enable_schedule,
            enable_workgraph=enable_workgraph,
            enable_mob=enable_mob,
            enable_web_search=enable_web_search,
            keep_alive=keep_alive,
            comms_name=comms_name,
            peer_meta=peer_meta,
            budget_limits=budget_limits,
            provider_params=provider_params,
            reasoning_effort=reasoning_effort,
            preload_skills=preload_skills,
            skill_refs=skill_refs,
            labels=labels,
            additional_instructions=additional_instructions,
            app_context=app_context,
            shell_env=shell_env,
            external_tools=external_tools,
            grant_gated_tools=grant_gated_tools,
        )
        self._opt_out_of_turn_session_events(params)
        raw = await self._request("session/create", params)
        result = self._parse_run_result(raw)
        return Session(self, result)

    def create_session_streaming(
        self,
        prompt: str | list[ContentBlock],
        *,
        injected_context: list[str | list[ContentBlock]] | None = None,
        transient_turn_context: str | None = None,
        model: str | None = None,
        provider: str | None = None,
        auth_binding: dict[str, str] | None = None,
        system_prompt: SystemPromptOverride | None = None,
        max_tokens: int | None = None,
        output_schema: dict[str, Any] | None = None,
        structured_output_retries: int | None = None,
        hooks_override: dict[str, Any] | None = None,
        enable_builtins: bool | None = None,
        enable_shell: bool | None = None,
        enable_memory: bool | None = None,
        enable_schedule: bool | None = None,
        enable_workgraph: bool | None = None,
        enable_mob: bool | None = None,
        enable_web_search: bool | None = None,
        keep_alive: bool | None = None,
        comms_name: str | None = None,
        peer_meta: dict[str, Any] | None = None,
        budget_limits: dict[str, Any] | None = None,
        provider_params: dict[str, Any] | None = None,
        reasoning_effort: ReasoningEffortLevel | None = None,
        preload_skills: list[SkillRef] | None = None,
        skill_refs: list[SkillRef] | None = None,
        labels: dict[str, str] | None = None,
        additional_instructions: list[str] | None = None,
        app_context: dict[str, Any] | None = None,
        shell_env: dict[str, str] | None = None,
        external_tools: list[dict[str, Any]] | None = None,
        grant_gated_tools: dict[str, list[str]] | None = None,
    ) -> EventStream:
        """Create a new session and stream typed events from the first turn.

        Returns an :class:`EventStream` async context manager::

            async with client.create_session_streaming("Hello!") as stream:
                async for event in stream:
                    match event:
                        case TextDelta(delta=chunk):
                            print(chunk, end="", flush=True)
                session_id = stream.session_id
                result = stream.result
        """
        if not self._dispatcher or not self._process or not self._process.stdin:
            raise MeerkatError("NOT_CONNECTED", "Client not connected")
        self._require_grant_gate_support(grant_gated_tools)
        self._require_reasoning_effort_support(reasoning_effort)
        params = self._build_create_params(
            prompt=prompt,
            injected_context=injected_context,
            transient_turn_context=transient_turn_context,
            model=model,
            provider=provider,
            auth_binding=auth_binding,
            system_prompt=system_prompt,
            max_tokens=max_tokens,
            output_schema=output_schema,
            structured_output_retries=structured_output_retries,
            hooks_override=hooks_override,
            enable_builtins=enable_builtins,
            enable_shell=enable_shell,
            enable_memory=enable_memory,
            enable_schedule=enable_schedule,
            enable_workgraph=enable_workgraph,
            enable_mob=enable_mob,
            enable_web_search=enable_web_search,
            keep_alive=keep_alive,
            comms_name=comms_name,
            peer_meta=peer_meta,
            budget_limits=budget_limits,
            provider_params=provider_params,
            reasoning_effort=reasoning_effort,
            preload_skills=preload_skills,
            skill_refs=skill_refs,
            labels=labels,
            additional_instructions=additional_instructions,
            app_context=app_context,
            shell_env=shell_env,
            external_tools=external_tools,
            grant_gated_tools=grant_gated_tools,
        )
        self._request_id += 1
        request_id = self._request_id
        event_queue = self._dispatcher.subscribe_pending_stream(request_id)
        response_future = self._dispatcher.expect_response(request_id)
        request = {
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "session/create",
            "params": params,
        }
        data = (json.dumps(request) + "\n").encode()
        return EventStream(
            session_id="",
            event_queue=event_queue,
            response_future=response_future,
            dispatcher=self._dispatcher,
            parse_result=self._parse_run_result,
            pending_send=(self._process.stdin, data),
            pending_request_id=request_id,
        )

    async def create_deferred_session(
        self,
        prompt: str | list[ContentBlock],
        *,
        injected_context: list[str | list[ContentBlock]] | None = None,
        model: str | None = None,
        provider: str | None = None,
        auth_binding: dict[str, str] | None = None,
        system_prompt: SystemPromptOverride | None = None,
        max_tokens: int | None = None,
        output_schema: dict[str, Any] | None = None,
        structured_output_retries: int | None = None,
        hooks_override: dict[str, Any] | None = None,
        enable_builtins: bool | None = None,
        enable_shell: bool | None = None,
        enable_memory: bool | None = None,
        enable_schedule: bool | None = None,
        enable_workgraph: bool | None = None,
        enable_mob: bool | None = None,
        enable_web_search: bool | None = None,
        keep_alive: bool | None = None,
        comms_name: str | None = None,
        peer_meta: dict[str, Any] | None = None,
        budget_limits: dict[str, Any] | None = None,
        provider_params: dict[str, Any] | None = None,
        reasoning_effort: ReasoningEffortLevel | None = None,
        preload_skills: list[SkillRef] | None = None,
        skill_refs: list[SkillRef] | None = None,
        labels: dict[str, str] | None = None,
        additional_instructions: list[str] | None = None,
        app_context: dict[str, Any] | None = None,
        shell_env: dict[str, str] | None = None,
        external_tools: list[dict[str, Any]] | None = None,
        grant_gated_tools: dict[str, list[str]] | None = None,
    ) -> DeferredSession:
        """Create a new session without running the first turn.

        Returns a :class:`~meerkat.DeferredSession` whose
        :meth:`~meerkat.DeferredSession.start_turn` executes the first turn
        with optional per-turn overrides.

        Example::

            deferred = await client.create_deferred_session(
                "Summarise this project",
                model="claude-sonnet-5-5",
            )
            result = await deferred.start_turn("Begin")
        """
        self._require_grant_gate_support(grant_gated_tools)
        self._require_reasoning_effort_support(reasoning_effort)
        params = self._build_create_params(
            prompt=prompt,
            injected_context=injected_context,
            model=model,
            provider=provider,
            auth_binding=auth_binding,
            system_prompt=system_prompt,
            max_tokens=max_tokens,
            output_schema=output_schema,
            structured_output_retries=structured_output_retries,
            hooks_override=hooks_override,
            enable_builtins=enable_builtins,
            enable_shell=enable_shell,
            enable_memory=enable_memory,
            enable_schedule=enable_schedule,
            enable_workgraph=enable_workgraph,
            enable_mob=enable_mob,
            enable_web_search=enable_web_search,
            keep_alive=keep_alive,
            comms_name=comms_name,
            peer_meta=peer_meta,
            budget_limits=budget_limits,
            provider_params=provider_params,
            reasoning_effort=reasoning_effort,
            preload_skills=preload_skills,
            skill_refs=skill_refs,
            labels=labels,
            additional_instructions=additional_instructions,
            app_context=app_context,
            shell_env=shell_env,
            external_tools=external_tools,
            grant_gated_tools=grant_gated_tools,
        )
        params["initial_turn"] = "deferred"
        raw = await self._request("session/create", params)
        context = "Invalid session/create deferred response"
        return DeferredSession(
            self,
            session_id=self._require_string_field(raw, "session_id", context),
            session_ref=self._optional_string_field(raw, "session_ref", context),
        )

    async def ask_help(
        self,
        question: str,
        *,
        prompt: str | None = None,
        execution_mode: HelpExecutionMode = "explain_only",
        model: str | None = None,
        provider: str | None = None,
        max_tokens: int | None = None,
    ) -> RunResult:
        """Ask Meerkat usage help through the dedicated ``help/ask`` RPC."""
        params: dict[str, Any] = {
            "question": question,
            "execution_mode": execution_mode,
        }
        if prompt is not None:
            params["prompt"] = prompt
        if model is not None:
            params["model"] = model
        if provider is not None:
            params["provider"] = provider
        if max_tokens is not None:
            params["max_tokens"] = max_tokens
        raw = await self._request("help/ask", params)
        return self._parse_run_result(raw)

    # -- Session queries ---------------------------------------------------

    async def list_sessions(
        self,
        *,
        labels: dict[str, str] | None = None,
        limit: int | None = None,
        offset: int | None = None,
    ) -> list[SessionSummary]:
        """List active sessions."""
        params: dict[str, Any] = {}
        if labels is not None:
            params["labels"] = labels
        if limit is not None:
            params["limit"] = limit
        if offset is not None:
            params["offset"] = offset
        result = await self._request("session/list", params)
        sessions = self._require_present_list_field(
            result, "sessions", "Invalid session/list response"
        )
        return [
            self._parse_session_summary(
                self._require_dict(
                    s, f"sessions[{idx}]", "Invalid session/list response"
                )
            )
            for idx, s in enumerate(sessions)
        ]

    async def read_session(self, session_id: str) -> SessionDetails:
        """Read detailed session state."""
        result = await self._request("session/read", {"session_id": session_id})
        return self._parse_session_details(result)

    def _opt_out_of_turn_session_events(self, params: CreateSessionParams | StartTurnParams) -> None:
        """Ask the server not to write this turn's events as ``session/event``.

        A call that does not stream its turn reads only the run result, so
        those copies would be parsed and dropped. Sent only to a server whose
        contract takes the field.
        """
        parts = _contract_parts(self._server_contract_version)
        if parts is not None and parts >= _TURN_SESSION_EVENTS_OPT_OUT_MIN_CONTRACT:
            params["session_events"] = False

    def _require_caller_idempotency_key_support(self) -> None:
        """Refuse a caller key before sending it to a server that would drop it."""
        parts = _contract_parts(self._server_contract_version)
        if parts is None or parts < _CALLER_IDEMPOTENCY_KEY_MIN_CONTRACT:
            minimum = ".".join(str(part) for part in _CALLER_IDEMPOTENCY_KEY_MIN_CONTRACT)
            raise CapabilityUnavailableError(
                "CAPABILITY_UNAVAILABLE",
                f"idempotency_key needs a server contract >= {minimum}; "
                f"this server reports {self._server_contract_version or 'none'}",
            )

    def _require_grant_gate_support(
        self, grant_gated_tools: dict[str, list[str]] | None
    ) -> None:
        """Refuse a grant gate before sending it to a server that would drop it."""
        if grant_gated_tools is None:
            return
        parts = _contract_parts(self._server_contract_version)
        if parts is None or parts < _GRANT_GATED_TOOLS_MIN_CONTRACT:
            minimum = ".".join(str(part) for part in _GRANT_GATED_TOOLS_MIN_CONTRACT)
            raise CapabilityUnavailableError(
                "CAPABILITY_UNAVAILABLE",
                f"grant_gated_tools needs a server contract >= {minimum}; "
                f"this server reports {self._server_contract_version or 'none'}",
            )

    def _require_reasoning_effort_support(self, reasoning_effort: Any) -> None:
        """Refuse a reasoning effort level before sending it to a server that would drop it."""
        if reasoning_effort is None:
            return
        parts = _contract_parts(self._server_contract_version)
        if parts is None or parts < _REASONING_EFFORT_MIN_CONTRACT:
            minimum = ".".join(str(part) for part in _REASONING_EFFORT_MIN_CONTRACT)
            raise CapabilityUnavailableError(
                "CAPABILITY_UNAVAILABLE",
                f"reasoning_effort needs a server contract >= {minimum}; "
                f"this server reports {self._server_contract_version or 'none'}",
            )

    async def send_external_event(
        self,
        session_id: str,
        event_type: str,
        payload: Any,
        *,
        blocks: list[ContentBlock] | None = None,
        idempotency_key: str | None = None,
    ) -> ExternalEventOutcome:
        """Append a durable external event input to a session runtime.

        With ``idempotency_key`` a retry admits nothing new: it answers
        ``outcome_type`` ``deduplicated`` naming the first admission in
        ``existing_id``. The same key with other event content raises the
        typed ``INPUT_IDEMPOTENCY_CONFLICT`` refusal. Object key order inside
        ``payload`` does not matter. The key is scoped to the session and kept
        for its life; it needs a server contract of 0.9.5 or later.
        """
        params: dict[str, Any] = {
            "session_id": session_id,
            "kind": "generic_json",
            "event_type": event_type,
            "payload": payload,
        }
        if blocks is not None:
            params["blocks"] = blocks
        if idempotency_key is not None:
            self._require_caller_idempotency_key_support()
            params["idempotency_key"] = idempotency_key
        return await self._request("session/external_event", params)

    async def send_peer_response_terminal(
        self,
        session_id: str,
        peer_id: PeerId,
        request_id: PeerCorrelationId,
        status: Literal["completed", "failed", "cancelled"],
        result: Any,
        *,
        display_name: str | None = None,
    ) -> ExternalEventOutcome:
        """Admit a correlated terminal peer response through the typed ingress."""
        params: dict[str, Any] = {
            "session_id": session_id,
            "peer_id": str(peer_id),
            "request_id": str(request_id),
            "status": status,
            "result": result,
        }
        if display_name is not None:
            params["display_name"] = display_name
        return await self._request("session/peer_response_terminal", params)

    async def inject_context(
        self,
        session_id: str,
        text: str,
        *,
        source: str | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any]:
        """Append one ordinary durable System message to a session."""
        params = {
            "session_id": session_id,
            "content": {"type": "text", "text": text},
        }
        if source:
            params["source"] = source
        if idempotency_key:
            params["idempotency_key"] = idempotency_key
        return await self._request("session/inject_context", params)

    async def input_state(
        self,
        session_id: str,
        *,
        input_id: str | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any] | None:
        """Read an input's stored runtime state by input id or idempotency key.

        Returns ``None`` when no input matches the selector — the durable
        reconciliation query for interrupted work after a host restart
        (terminal outcome, resolving run id, boundary sequence).
        """
        if (input_id is None) == (idempotency_key is None):
            raise ValueError(
                "exactly one of input_id or idempotency_key must be provided"
            )
        params: dict[str, Any] = {"session_id": session_id}
        if input_id is not None:
            params["selector"] = {"by": "input_id", "value": input_id}
        else:
            params["selector"] = {"by": "idempotency_key", "value": idempotency_key}
        result = await self._request("session/input_status", params)
        state = result.get("state")
        return state if isinstance(state, dict) else None

    async def no_action_record(
        self,
        session_id: str,
        *,
        run_id: str | None = None,
    ) -> WireNoActionRecord | None:
        """Read the session's record of a run that ended by declaring no action.

        The answer is the record, with the id of its run (``run_id``) beside
        the declared ``reason``, or ``None``. With ``run_id`` given, the
        record is answered only if it is that run's; another run's record is
        never answered in its place. Without it, the answer is the one
        record the session's stored document holds, and its ``run_id`` says
        which run that is: compare it with the run you mean. A later run
        that has stored nothing and that the answering server does not host
        is not known to the read, so the record can name an earlier run
        than the session's newest.

        ``None`` means that nothing is on record for the question asked: the
        run did not declare, or the session holds no record for that run.
        The answer does not tell the two apart. A session whose first turn
        has not run answers ``None``; an unknown session is refused as any
        other read of it.

        ``reason`` is the word the server sent, unchanged. The words this
        SDK knows are :data:`~meerkat.NO_ACTION_REASONS`; a word outside
        them is a reason a later server added, not an error. The record
        shows the session's stored document; it does not say who wrote it.
        """
        params: dict[str, Any] = {"session_id": session_id}
        if run_id is not None:
            params["run_id"] = run_id
        result = await self._request("session/no_action_record", params)
        return parse_no_action_record(
            result.get("record"), "Invalid session/no_action_record response"
        )

    async def read_session_history(
        self,
        session_id: str,
        *,
        offset: int = 0,
        limit: int | None = None,
    ) -> SessionHistory:
        """Read paginated session transcript history."""
        params: dict[str, Any] = {"session_id": session_id, "offset": offset}
        if limit is not None:
            params["limit"] = limit
        raw = await self._request("session/history", params)
        return self._parse_session_history(raw)

    async def export_session_atif(
        self,
        session_id: str,
        *,
        agent_name: str | None = None,
        agent_version: str | None = None,
        model_name: str | None = None,
    ) -> dict[str, Any]:
        """Export the session's durable event log as an ATIF trajectory."""
        params: dict[str, Any] = {"session_id": session_id}
        if agent_name is not None:
            params["agent_name"] = agent_name
        if agent_version is not None:
            params["agent_version"] = agent_version
        if model_name is not None:
            params["model_name"] = model_name
        return await self._request("session/export_atif", params)

    async def read_session_transcript_revision(
        self,
        session_id: str,
        revision: str,
        *,
        offset: int = 0,
        limit: int | None = None,
    ) -> SessionTranscriptRevision:
        """Read paginated transcript history for a retained revision."""
        params: dict[str, Any] = {
            "session_id": session_id,
            "revision": revision,
            "offset": offset,
        }
        if limit is not None:
            params["limit"] = limit
        raw = await self._request("session/transcript_revision", params)
        return self._parse_session_transcript_revision(raw)

    async def list_session_transcript_revisions(
        self,
        session_id: str,
        *,
        offset: int | None = None,
        limit: int | None = None,
    ) -> SessionTranscriptRevisionList:
        """List retained transcript revision commits with the current head."""
        params: dict[str, Any] = {"session_id": session_id}
        if offset is not None:
            params["offset"] = offset
        if limit is not None:
            params["limit"] = limit
        raw = await self._request("session/transcript_revisions", params)
        return self._parse_session_transcript_revision_list(raw)

    async def fork_session_at(
        self,
        session_id: str,
        message_index: int,
        *,
        running_behavior: TranscriptEditRunningBehavior | None = None,
        tool_access_policy: WireToolAccessPolicy | dict[str, Any] | None = None,
        inherited_instructions: ForkInstructionPolicy | None = None,
    ) -> SessionForkResult:
        """Fork an idle session at a transcript message index.

        ``inherited_instructions`` decides what happens to instruction
        activations the child would inherit; see ``ForkInstructionPolicy``.
        """
        params: dict[str, Any] = {
            "session_id": session_id,
            "message_index": message_index,
        }
        if running_behavior is not None:
            params["running_behavior"] = running_behavior
        if tool_access_policy is not None:
            params["tool_access_policy"] = _wire_value(tool_access_policy)
        if inherited_instructions is not None:
            params["inherited_instructions"] = inherited_instructions
        raw: RpcSessionForkResult | dict[str, Any] = await self._request(
            "session/fork_at", params
        )
        return self._parse_session_fork_result(raw)

    async def fork_session_replace(
        self,
        session_id: str,
        message_index: int,
        replacement: TranscriptReplacement,
        *,
        running_behavior: TranscriptEditRunningBehavior | None = None,
        tool_access_policy: WireToolAccessPolicy | dict[str, Any] | None = None,
        inherited_instructions: ForkInstructionPolicy | None = None,
    ) -> SessionForkResult:
        """Fork an idle session and apply a typed transcript replacement.

        ``inherited_instructions`` decides what happens to instruction
        activations the child would inherit; see ``ForkInstructionPolicy``.
        """
        params: dict[str, Any] = {
            "session_id": session_id,
            "message_index": message_index,
            "replacement": replacement,
        }
        if running_behavior is not None:
            params["running_behavior"] = running_behavior
        if tool_access_policy is not None:
            params["tool_access_policy"] = _wire_value(tool_access_policy)
        if inherited_instructions is not None:
            params["inherited_instructions"] = inherited_instructions
        raw: RpcSessionForkResult | dict[str, Any] = await self._request(
            "session/fork_replace", params
        )
        return self._parse_session_fork_result(raw)

    async def rewrite_session_transcript(
        self,
        session_id: str,
        selection: TranscriptRewriteSelection,
        replacement: list[TranscriptRewriteInputMessage],
        reason: TranscriptRewriteReason,
        *,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
        running_behavior: TranscriptEditRunningBehavior | None = None,
    ) -> SessionTranscriptRewriteResult:
        """Commit a typed same-session transcript rewrite."""
        params: dict[str, Any] = {
            "session_id": session_id,
            "selection": selection,
            "replacement": [
                self._serialize_transcript_rewrite_message(message)
                for message in replacement
            ],
            "reason": reason,
        }
        if actor is not None:
            params["actor"] = actor
        if expected_parent_revision is not None:
            params["expected_parent_revision"] = expected_parent_revision
        if running_behavior is not None:
            params["running_behavior"] = running_behavior
        raw = await self._request("session/rewrite_transcript", params)
        return self._parse_session_transcript_rewrite_result(raw)

    async def update_system_prompt(
        self,
        session_id: str,
        key: str,
        content: str,
        *,
        expected_version: int | None = None,
        target_message_index: int | None = None,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
    ) -> SystemPromptUpdateResult:
        """Explicitly replace one durable versioned system-prompt key."""
        params = RpcUpdateSystemPromptParams(
            session_id=session_id,
            key=key,
            content=content,
            expected_version=expected_version,
            target_message_index=target_message_index,
            actor=actor,
            expected_parent_revision=expected_parent_revision,
        )
        raw: RpcSystemPromptUpdateResult | dict[str, Any] = await self._request(
            "session/update_system_prompt",
            _wire_params(params),
        )
        return self._parse_system_prompt_update_result(_wire_value(raw))

    async def activate_instruction(
        self,
        session_id: str,
        activation: InstructionActivationRequest,
    ) -> InstructionActivationReceipt:
        """Activate one immutable instruction revision at a safe boundary."""
        raw = await self._request(
            "session/activate_instruction",
            {
                "session_id": session_id,
                "activation": _wire_value(activation),
            },
        )
        return self._parse_instruction_activation_receipt(raw)

    async def instruction_activations(
        self,
        session_id: str,
        *,
        namespace: str | None = None,
        key: str | None = None,
        offset: int | None = None,
        limit: int = 100,
    ) -> InstructionActivationReadPage:
        """Read authoritative durable activation records in transcript order."""
        params: dict[str, Any] = {"session_id": session_id, "limit": limit}
        if namespace is not None:
            params["namespace"] = namespace
        if key is not None:
            params["key"] = key
        if offset is not None:
            params["offset"] = offset
        raw = await self._request("session/instruction_activations", params)
        return self._parse_instruction_activation_read_page(raw)

    # -- Operator instructions ---------------------------------------------

    async def set_session_instruction(
        self,
        session_id: str,
        namespace: str,
        key: str,
        revision: int,
        body: str,
        *,
        content_sha256: str | None = None,
    ) -> SessionInstructionWriteResult:
        """Record one session-owned operator instruction: the slot's body at
        a revision, applied at the session's next fresh run start.

        A mob member's session is refused ``owned_by_mob``: write to it with
        :meth:`set_mob_instruction` and a member target. A refusal raises
        :class:`MeerkatError`; :func:`meerkat.errors.instruction_set_code`
        reads its closed code.
        """
        params: dict[str, Any] = {
            "session_id": session_id,
            "namespace": namespace,
            "key": key,
            "revision": revision,
            "body": body,
        }
        if content_sha256 is not None:
            params["content_sha256"] = content_sha256
        raw = await self._request("session/set_instruction", params)
        return parse_session_instruction_write_result(
            raw, "Invalid session/set_instruction response"
        )

    async def revoke_session_instruction(
        self,
        session_id: str,
        namespace: str,
        key: str,
        revision: int,
    ) -> SessionInstructionWriteResult:
        """Revoke one session-owned operator instruction at a higher revision."""
        raw = await self._request(
            "session/revoke_instruction",
            {
                "session_id": session_id,
                "namespace": namespace,
                "key": key,
                "revision": revision,
            },
        )
        return parse_session_instruction_write_result(
            raw, "Invalid session/revoke_instruction response"
        )

    async def session_instruction_status(
        self, session_id: str
    ) -> SessionInstructionStatus:
        """Read a session's committed operator-instruction state without
        materializing the session."""
        raw = await self._request(
            "session/instruction_status", {"session_id": session_id}
        )
        return parse_session_instruction_status(
            raw, "Invalid session/instruction_status response"
        )

    async def session_guidance_status(self, session_id: str) -> SessionGuidanceStatus:
        """Read where a session stands with each guidance the product gives
        it (see :mod:`meerkat.guidance`), from its committed document, without
        materializing the session."""
        raw = await self._request(
            "session/guidance_status", {"session_id": session_id}
        )
        return parse_session_guidance_status(
            raw, "Invalid session/guidance_status response"
        )

    async def set_mob_instruction(
        self,
        mob_id: str,
        namespace: str,
        key: str,
        revision: int,
        body: str,
        target: InstructionTarget,
        *,
        content_sha256: str | None = None,
    ) -> MobInstructionWriteResult:
        """Write one operator instruction for the members ``target`` selects:
        ``{"kind": "mob"}``, ``{"kind": "profile", "profile": ...}`` or
        ``{"kind": "member", "agent_identity": ...}``, the last optionally
        with ``"include_forks": True`` for the member and the forks of its
        fork family.

        Returns once the record is in the mob's journal; delivery to the
        members is asynchronous (see :meth:`mob_instruction_status`).
        """
        params: dict[str, Any] = {
            "mob_id": mob_id,
            "namespace": namespace,
            "key": key,
            "revision": revision,
            "body": body,
            "target": dict(target),
        }
        if content_sha256 is not None:
            params["content_sha256"] = content_sha256
        raw = await self._request("mob/set_instruction", params)
        return parse_mob_instruction_write_result(
            raw, "Invalid mob/set_instruction response"
        )

    async def revoke_mob_instruction(
        self,
        mob_id: str,
        namespace: str,
        key: str,
        revision: int,
    ) -> MobInstructionWriteResult:
        """Revoke one operator instruction of a mob at a higher revision; the
        record keeps its target."""
        raw = await self._request(
            "mob/revoke_instruction",
            {
                "mob_id": mob_id,
                "namespace": namespace,
                "key": key,
                "revision": revision,
            },
        )
        return parse_mob_instruction_write_result(
            raw, "Invalid mob/revoke_instruction response"
        )

    async def mob_instruction_status(
        self,
        mob_id: str,
        *,
        namespace: str | None = None,
        key: str | None = None,
        agent_identity: str | None = None,
        profile: str | None = None,
        offset: int | None = None,
        limit: int | None = None,
    ) -> MobInstructionStatus:
        """Read a mob's operator-instruction records and one page of members
        (``limit`` 1 to 200, 100 when absent), without waking a member."""
        params: dict[str, Any] = {"mob_id": mob_id}
        for name, value in (
            ("namespace", namespace),
            ("key", key),
            ("agent_identity", agent_identity),
            ("profile", profile),
            ("offset", offset),
            ("limit", limit),
        ):
            if value is not None:
                params[name] = value
        raw = await self._request("mob/instruction_status", params)
        return parse_mob_instruction_status(
            raw, "Invalid mob/instruction_status response"
        )

    async def restore_session_transcript_revision(
        self,
        session_id: str,
        revision: str,
        reason: TranscriptRewriteReason,
        *,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
        running_behavior: TranscriptEditRunningBehavior | None = None,
    ) -> SessionTranscriptRewriteResult:
        """Commit a typed rewrite that restores a retained transcript revision."""
        params: dict[str, Any] = {
            "session_id": session_id,
            "revision": revision,
            "reason": reason,
        }
        if actor is not None:
            params["actor"] = actor
        if expected_parent_revision is not None:
            params["expected_parent_revision"] = expected_parent_revision
        if running_behavior is not None:
            params["running_behavior"] = running_behavior
        raw = await self._request("session/restore_transcript_revision", params)
        return self._parse_session_transcript_rewrite_result(raw)

    async def get_blob(self, blob_id: str) -> BlobPayload:
        raw = await self._request("blob/get", {"blob_id": blob_id})
        context = "Invalid blob/get response"
        return BlobPayload(
            blob_id=self._require_string_field(raw, "blob_id", context),
            media_type=self._require_string_field(raw, "media_type", context),
            data_base64=self._require_string_field(raw, "data", context),
        )

    async def get_runtime_host_info(self) -> dict[str, Any]:
        return await self._request("runtime/host_info", {})

    async def get_runtime_host_capabilities(self) -> dict[str, Any]:
        return await self._request("runtime/capabilities", {})

    async def get_runtime_host_health(self) -> dict[str, Any]:
        return await self._request("runtime/health", {})

    @staticmethod
    def _parse_job_summary(raw: Any, context: str) -> JobSummary:
        value = MeerkatClient._require_dict(raw, "job", context)
        runner_raw = MeerkatClient._require_dict(value.get("runner"), "runner", context)
        progress_raw = value.get("progress")
        progress = (
            None
            if progress_raw is None
            else JobProgress(
                cursor=MeerkatClient._require_non_negative_integer_field(
                    MeerkatClient._require_dict(progress_raw, "progress", context),
                    "cursor",
                    context,
                ),
                detail=MeerkatClient._require_present_string_field(
                    MeerkatClient._require_dict(progress_raw, "progress", context),
                    "detail",
                    context,
                ),
            )
        )
        terminal_raw = value.get("terminal_result")
        if terminal_raw is not None:
            terminal = MeerkatClient._require_dict(
                terminal_raw, "terminal_result", context
            )
            terminal_kind = MeerkatClient._require_string_field(
                terminal, "kind", context
            )
            if terminal_kind not in {
                "succeeded",
                "failed",
                "cancelled",
                "worker_lost",
                "needs_attention",
            }:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported terminal_result.kind {terminal_kind!r}",
                )
        return JobSummary(
            attempt_count=MeerkatClient._require_non_negative_integer_field(
                value, "attempt_count", context
            ),
            cancel_requested=MeerkatClient._require_bool_field(
                value, "cancel_requested", context
            ),
            delivery_backlog=MeerkatClient._require_non_negative_integer_field(
                value, "delivery_backlog", context
            ),
            job_id=MeerkatClient._require_string_field(value, "job_id", context),
            phase=cast(
                Any,
                MeerkatClient._require_string_field(value, "phase", context),
            ),
            restart_class=cast(
                Any,
                MeerkatClient._require_string_field(value, "restart_class", context),
            ),
            runner=JobRunner(
                name=MeerkatClient._require_string_field(runner_raw, "name", context),
                version=MeerkatClient._require_string_field(
                    runner_raw, "version", context
                ),
            ),
            subscription_count=MeerkatClient._require_non_negative_integer_field(
                value, "subscription_count", context
            ),
            progress=progress,
            terminal_result=cast(JobTerminalResult | None, terminal_raw),
        )

    @staticmethod
    def _parse_job_get_result(raw: Any, context: str) -> JobsGetResult:
        result = MeerkatClient._require_dict(raw, "result", context)
        return JobsGetResult(
            job=MeerkatClient._parse_job_summary(result.get("job"), context)
        )

    @staticmethod
    def _parse_mob_member_job_result(raw: Any, context: str) -> MobMemberJobResult:
        result = MeerkatClient._require_dict(raw, "result", context)
        cancel_cause = result.get("cancel_cause")
        # The cause vocabulary may grow: any word is kept as it came.
        if cancel_cause is not None and not isinstance(cancel_cause, str):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: cancel_cause must be a string",
            )
        return MobMemberJobResult(
            job=MeerkatClient._parse_job_summary(result.get("job"), context),
            cancel_cause=cancel_cause,
        )

    async def jobs_get(self, params: JobsGetParams) -> JobsGetResult:
        return self._parse_job_get_result(
            await self._request("jobs/get", _wire_params(params)),
            "Invalid jobs/get response",
        )

    async def jobs_list(self, params: JobsListParams) -> JobsListResult:
        raw = await self._request("jobs/list", _wire_params(params))
        jobs = self._require_present_list_field(
            raw, "jobs", "Invalid jobs/list response"
        )
        return JobsListResult(
            jobs=[
                self._parse_job_summary(
                    job, f"Invalid jobs/list response jobs[{index}]"
                )
                for index, job in enumerate(jobs)
            ]
        )

    async def jobs_cancel(self, params: JobsCancelParams) -> JobsCancelResult:
        result = self._parse_job_get_result(
            await self._request("jobs/cancel", _wire_params(params)),
            "Invalid jobs/cancel response",
        )
        return JobsCancelResult(job=result.job)

    async def jobs_progress(self, params: JobsProgressParams) -> JobsProgressResult:
        raw = await self._request("jobs/progress", _wire_params(params))
        progress_raw = raw.get("progress")
        progress = (
            None
            if progress_raw is None
            else JobProgress(
                cursor=self._require_non_negative_integer_field(
                    self._require_dict(
                        progress_raw, "progress", "Invalid jobs/progress response"
                    ),
                    "cursor",
                    "Invalid jobs/progress response",
                ),
                detail=self._require_present_string_field(
                    self._require_dict(
                        progress_raw, "progress", "Invalid jobs/progress response"
                    ),
                    "detail",
                    "Invalid jobs/progress response",
                ),
            )
        )
        return JobsProgressResult(
            job_id=self._require_string_field(
                raw, "job_id", "Invalid jobs/progress response"
            ),
            phase=cast(
                Any,
                self._require_string_field(
                    raw, "phase", "Invalid jobs/progress response"
                ),
            ),
            progress=progress,
        )

    async def jobs_result(self, params: JobsResultParams) -> JobsResultResult:
        raw = await self._request("jobs/result", _wire_params(params))
        return JobsResultResult(
            job_id=self._require_string_field(
                raw, "job_id", "Invalid jobs/result response"
            ),
            phase=cast(
                Any,
                self._require_string_field(
                    raw, "phase", "Invalid jobs/result response"
                ),
            ),
            result=cast(JobTerminalResult | None, raw.get("result")),
        )

    async def jobs_artifacts(self, params: JobsArtifactsParams) -> JobsArtifactsResult:
        raw = await self._request("jobs/artifacts", _wire_params(params))
        artifacts = self._require_present_list_field(
            raw, "artifacts", "Invalid jobs/artifacts response"
        )
        return JobsArtifactsResult(
            job_id=self._require_string_field(
                raw, "job_id", "Invalid jobs/artifacts response"
            ),
            artifacts=[
                JobArtifactRef(
                    reference=self._require_string_field(
                        self._require_dict(
                            item, "artifact", "Invalid jobs/artifacts response"
                        ),
                        "reference",
                        "Invalid jobs/artifacts response",
                    )
                )
                for item in artifacts
            ],
        )

    async def jobs_retry(self, params: JobsRetryParams) -> JobsRetryResult:
        result = self._parse_job_get_result(
            await self._request("jobs/retry", _wire_params(params)),
            "Invalid jobs/retry response",
        )
        return JobsRetryResult(job=result.job)

    async def jobs_health(self) -> JobsHealthResult:
        raw = await self._request("jobs/health", {})
        health = self._require_dict(
            raw.get("detached_jobs"), "detached_jobs", "Invalid jobs/health response"
        )
        return JobsHealthResult(
            detached_jobs=JobHealthSummary(
                awaiting_members=self._require_non_negative_integer_field(
                    health, "awaiting_members", "Invalid jobs/health response"
                ),
                coverage=self._parse_job_health_coverage(
                    health.get("coverage"), "Invalid jobs/health response"
                ),
                pending_outbox_jobs=self._require_non_negative_integer_field(
                    health, "pending_outbox_jobs", "Invalid jobs/health response"
                ),
                runtime_inbox_backlog=self._require_non_negative_integer_field(
                    health, "runtime_inbox_backlog", "Invalid jobs/health response"
                ),
                needs_attention=self._require_non_negative_integer_field(
                    health, "needs_attention", "Invalid jobs/health response"
                ),
                queued=self._require_non_negative_integer_field(
                    health, "queued", "Invalid jobs/health response"
                ),
                running=self._require_non_negative_integer_field(
                    health, "running", "Invalid jobs/health response"
                ),
                stale_leases=self._require_non_negative_integer_field(
                    health, "stale_leases", "Invalid jobs/health response"
                ),
                status=cast(
                    Any,
                    self._require_string_field(
                        health, "status", "Invalid jobs/health response"
                    ),
                ),
            )
        )

    async def jobs_subscribe(self, params: JobsSubscribeParams) -> JobsSubscribeResult:
        result = self._parse_job_get_result(
            await self._request("jobs/subscribe", _wire_params(params)),
            "Invalid jobs/subscribe response",
        )
        return JobsSubscribeResult(job=result.job)

    async def jobs_unsubscribe(
        self, params: JobsUnsubscribeParams
    ) -> JobsUnsubscribeResult:
        result = self._parse_job_get_result(
            await self._request("jobs/unsubscribe", _wire_params(params)),
            "Invalid jobs/unsubscribe response",
        )
        return JobsUnsubscribeResult(job=result.job)

    async def monitors_start(self, params: MonitorsStartParams) -> MonitorsStartResult:
        result = self._parse_job_get_result(
            await self._request("monitors/start", _wire_params(params)),
            "Invalid monitors/start response",
        )
        return MonitorsStartResult(job=result.job)

    async def meta_job_heartbeat(
        self, params: MetaJobHeartbeatParams
    ) -> MetaJobMutationResult:
        return MetaJobMutationResult(
            job=self._parse_job_get_result(
                await self._request("meta/jobs/heartbeat", _wire_params(params)),
                "Invalid meta/jobs/heartbeat response",
            ).job
        )

    async def meta_job_progress(
        self, params: MetaJobProgressParams
    ) -> MetaJobMutationResult:
        return MetaJobMutationResult(
            job=self._parse_job_get_result(
                await self._request("meta/jobs/progress", _wire_params(params)),
                "Invalid meta/jobs/progress response",
            ).job
        )

    async def meta_job_checkpoint(
        self, params: MetaJobCheckpointParams
    ) -> MetaJobMutationResult:
        return MetaJobMutationResult(
            job=self._parse_job_get_result(
                await self._request("meta/jobs/checkpoint", _wire_params(params)),
                "Invalid meta/jobs/checkpoint response",
            ).job
        )

    async def meta_job_complete(
        self, params: MetaJobCompleteParams
    ) -> MetaJobMutationResult:
        return MetaJobMutationResult(
            job=self._parse_job_get_result(
                await self._request("meta/jobs/complete", _wire_params(params)),
                "Invalid meta/jobs/complete response",
            ).job
        )

    async def meta_job_fail(
        self, params: MetaJobFailParams
    ) -> MetaJobMutationResult:
        return MetaJobMutationResult(
            job=self._parse_job_get_result(
                await self._request("meta/jobs/fail", _wire_params(params)),
                "Invalid meta/jobs/fail response",
            ).job
        )

    async def meta_job_cancel_ack(
        self, params: MetaJobCancelAckParams
    ) -> MetaJobMutationResult:
        return MetaJobMutationResult(
            job=self._parse_job_get_result(
                await self._request("meta/jobs/cancel_ack", _wire_params(params)),
                "Invalid meta/jobs/cancel_ack response",
            ).job
        )

    async def request_approval(self, params: ApprovalRequestParams) -> dict[str, Any]:
        return await self._request("approval/request", _wire_params(params))

    async def list_approvals(
        self, params: dict[str, Any] | None = None
    ) -> dict[str, Any]:
        return await self._request("approval/list", params or {})

    async def get_approval(self, params: ApprovalGetParams) -> dict[str, Any]:
        return await self._request("approval/get", _wire_params(params))

    async def decide_approval(self, params: ApprovalDecideParams) -> dict[str, Any]:
        return await self._request("approval/decide", _wire_params(params))

    @staticmethod
    def _tool_grant_subject(
        session_id: str | None, mob_id: str | None, identity: str | None
    ) -> dict[str, Any]:
        """The ``tool_grants/*`` subject: a session, or a mob member identity."""
        if session_id is not None:
            if mob_id is not None or identity is not None:
                raise ValueError(
                    "name either session_id or mob_id with identity, not both"
                )
            return {"kind": "session", "session_id": session_id}
        if mob_id is None or identity is None:
            raise ValueError("name either session_id or mob_id with identity")
        return {"kind": "identity", "mob_id": mob_id, "identity": identity}

    async def grant_tool(
        self,
        session_id: str | None = None,
        *,
        tool: str | None = None,
        family: str | None = None,
        duration_ms: int | None = None,
        expires_at_ms: int | None = None,
        reason: str | None = None,
        scope: str | None = None,
        mob_id: str | None = None,
        identity: str | None = None,
        decision_ref: str | None = None,
        mcp_server: str | None = None,
        server_tools: list[str] | None = None,
    ) -> dict[str, Any]:
        """Grant one of a subject's grant-gated tool names, tool families or
        MCP servers.

        The subject is a session (``session_id``) or a mob member identity
        (``mob_id`` and ``identity``): an identity's grant applies to the
        member's builds in the mob's running incarnation, across respawns.
        Name exactly one of ``tool``, ``family`` and ``mcp_server``: the
        session's build, or the member's gate (its profile's joined with its
        role's), must gate it. A server grant covers every tool the server
        provides, or with ``server_tools`` (a non-empty list) only those of
        them. Bound the grant by exactly one of ``duration_ms`` and
        ``expires_at_ms`` (UNIX ms), at most the server's maximum lifetime.
        ``scope="current_run"`` also scopes the grant to the run the subject
        is running now (an identity's: the run of the session its member
        holds on the server): it opens the target in that run only and ends
        with it, and a subject that runs no turn refuses it (the request
        refusal ``run_not_active``: error ``data``
        ``{"kind": "tool_grant_request_refused", "tool_grant_request_refusal":
        {"kind": "run_not_active"}}``). Omitted, or ``"window"``, the grant
        lasts for its window. ``decision_ref`` records the host's reference
        to the decision it made before issuing, as attribution. Returns the
        ``tool_grants/grant`` result, ``{"grant": {...}}``: a family grant's
        ``target.names`` are the names the server took for it, and an
        identity grant's ``applies`` says whether the member's running build
        gates the target.
        """
        if sum(target is not None for target in (tool, family, mcp_server)) != 1:
            raise ValueError("exactly one of tool, family or mcp_server must be provided")
        if server_tools is not None and mcp_server is None:
            raise ValueError("server_tools narrows an mcp_server grant only")
        if (duration_ms is None) == (expires_at_ms is None):
            raise ValueError(
                "exactly one of duration_ms or expires_at_ms must be provided"
            )
        if scope is not None and scope not in ("window", "current_run"):
            raise ValueError('scope must be "window" or "current_run"')
        target: dict[str, Any]
        if tool is not None:
            target = {"kind": "tool", "name": tool}
        elif family is not None:
            target = {"kind": "family", "family": family}
        else:
            target = {"kind": "mcp_server", "server": mcp_server}
            if server_tools is not None:
                target["tools"] = list(server_tools)
        params: dict[str, Any] = {
            "subject": self._tool_grant_subject(session_id, mob_id, identity),
            "target": target,
        }
        if duration_ms is not None:
            params["duration_ms"] = duration_ms
        if expires_at_ms is not None:
            params["expires_at_ms"] = expires_at_ms
        if reason is not None:
            params["reason"] = reason
        if scope is not None:
            params["scope"] = {"kind": scope}
        if decision_ref is not None:
            params["decision_ref"] = decision_ref
        return await self._request("tool_grants/grant", params)

    async def request_tool_grant(
        self,
        session_id: str | None = None,
        *,
        tool: str | None = None,
        family: str | None = None,
        duration_ms: int,
        scope: str | None = None,
        reason: str | None = None,
        mob_id: str | None = None,
        identity: str | None = None,
    ) -> dict[str, Any]:
        """Ask for a grant of a subject's grant-gated tool name or tool family
        that a person approves.

        The subject is a session (``session_id``) or a mob member identity
        (``mob_id`` and ``identity``), as for :meth:`grant_tool`. Name exactly
        one of ``tool`` and ``family``, as for :meth:`grant_tool`.
        ``duration_ms`` bounds the grant from its issuance, at most the
        server's maximum lifetime; ``scope="current_run"`` also scopes it to
        the run the subject is running now (an identity's: the run of the
        session its member holds on the server). The server holds a durable
        decision of kind ``tool_grant.issue`` and issues nothing: once a
        person approves the decision, the server issues the grant under the
        id the result names. Returns ``{"grant": {...}, "decision": {...}}``:
        the request as a list shows it (status ``requested``) and its
        decision. A server whose persistence keeps no durable decisions
        answers capability unavailable. Needs a Meerkat 0.9.11 or newer
        server: an older one answers method not found (``-32601``), raised
        as a :class:`MeerkatError` that names the method.
        """
        if (tool is None) == (family is None):
            raise ValueError("exactly one of tool or family must be provided")
        if scope is not None and scope not in ("window", "current_run"):
            raise ValueError('scope must be "window" or "current_run"')
        target: dict[str, Any] = (
            {"kind": "tool", "name": tool}
            if tool is not None
            else {"kind": "family", "family": family}
        )
        params: dict[str, Any] = {
            "subject": self._tool_grant_subject(session_id, mob_id, identity),
            "target": target,
            "duration_ms": duration_ms,
        }
        if scope is not None:
            params["scope"] = {"kind": scope}
        if reason is not None:
            params["reason"] = reason
        with _decision_method_served("tool_grants/request"):
            return await self._request("tool_grants/request", params)

    async def revoke_tool_grant(
        self, grant_id: str, *, reason: str | None = None
    ) -> dict[str, Any]:
        """Revoke a scoped tool grant before its deadline.

        Idempotent: revoking a grant that already ended answers it as it
        stands. Returns ``{"grant": {...}, "changed": bool}``, ``changed``
        true only when this revoke ended the grant.
        """
        params: dict[str, Any] = {"grant_id": grant_id}
        if reason is not None:
            params["reason"] = reason
        return await self._request("tool_grants/revoke", params)

    async def list_tool_grants(
        self,
        session_id: str | None = None,
        *,
        include_ended: bool = False,
        mob_id: str | None = None,
        identity: str | None = None,
    ) -> dict[str, Any]:
        """List a subject's scoped tool grants, each due one read as expired.

        The subject is a session (``session_id``) or a mob member identity
        (``mob_id`` and ``identity``); a retired identity's history stays
        readable. Ended (expired, revoked or run-ended) grants are listed
        only with ``include_ended``. On a 0.9.11 or newer server that keeps
        durable decisions, the subject's grant requests
        (:meth:`request_tool_grant`) follow its grants: open and approved ones
        as ``requested`` and, with ``include_ended``, recently declined ones
        as ``declined``. Returns ``{"grants": [...]}``, with an
        ``"unreadable"`` list naming any stored grant the server cannot read.
        For a member identity in the mob's roster the result also carries
        ``"gate"``: ``"running"``, what the member's live build gates and the
        names it ignored as not mounted (``None`` when no build of it is live
        on the server), and ``"next_build"``, the gate its next build
        resolves. The gate is advisory.
        """
        params: dict[str, Any] = {
            "subject": self._tool_grant_subject(session_id, mob_id, identity),
            "include_ended": include_ended,
        }
        return await self._request("tool_grants/list", params)

    async def tool_grant_audit(
        self,
        session_id: str | None = None,
        *,
        after_sequence: int | None = None,
        limit: int | None = None,
        mob_id: str | None = None,
        identity: str | None = None,
    ) -> dict[str, Any]:
        """Read a page of the audit log of a subject's scoped tool grants.

        The subject is a session (``session_id``) or a mob member identity
        (``mob_id`` and ``identity``). Rows come in sequence order, after
        ``after_sequence`` when given. Returns ``{"rows": [...]}``, with
        ``"next_sequence"`` while more rows may follow: pass it as the next
        page's ``after_sequence``. A row the server cannot read is named in
        ``"unreadable"``.
        """
        params: dict[str, Any] = {
            "subject": self._tool_grant_subject(session_id, mob_id, identity),
        }
        if after_sequence is not None:
            params["after_sequence"] = after_sequence
        if limit is not None:
            params["limit"] = limit
        return await self._request("tool_grants/audit", params)

    async def list_decisions(
        self,
        *,
        kind: str | None = None,
        phase: str | None = None,
        approver_id: str | None = None,
        requester: str | None = None,
        after: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """List a page of the server's durable decisions, in decision id order.

        Every given filter must match; ``requester`` is a principal key. A
        page holds 100 decisions unless ``limit`` asks for another size, at
        most 500. Returns ``{"decisions": [...], "unreadable": [...]}``, with
        ``"next_after"`` while more decisions may follow: pass it as the next
        page's ``after``. A server whose persistence keeps no durable
        decisions answers capability unavailable. Needs a Meerkat 0.9.11 or
        newer server: an older one answers method not found (``-32601``),
        raised as a :class:`MeerkatError` that names the method.

        A list on the stdio connection this client opens is more than a read
        when the server is a Unix build with local authorization: before it
        answers, the server shows the connection's operator each decision of
        the page that is open, waits for a human and is held for an approver
        id the operator acts for (once per connection), and records each
        presentation. Such a decision that opens while the connection is open
        is shown at once, without a list. The server writes a
        ``decision/notice`` for each decision it shows; this client drops
        those notices.
        """
        params: dict[str, Any] = {}
        if kind is not None:
            params["kind"] = kind
        if phase is not None:
            params["phase"] = phase
        if approver_id is not None:
            params["approver_id"] = approver_id
        if requester is not None:
            params["requester"] = requester
        if after is not None:
            params["after"] = after
        if limit is not None:
            params["limit"] = limit
        with _decision_method_served("decision/list"):
            return await self._request("decision/list", params)

    async def get_decision(
        self, decision_id: str, *, include_request: bool = False
    ) -> dict[str, Any]:
        """Read one durable decision, its expiry recorded once its deadline passed.

        The held request is in the answer only with ``include_request``.
        Returns ``{"decision": {...}}``. Needs a Meerkat 0.9.11 or newer
        server: an older one answers method not found (``-32601``), raised
        as a :class:`MeerkatError` that names the method.
        """
        params: dict[str, Any] = {"decision_id": decision_id}
        if include_request:
            params["include_request"] = True
        with _decision_method_served("decision/get"):
            return await self._request("decision/get", params)

    async def decision_rendering(
        self, decision_id: str, *, max_part_bytes: int | None = None
    ) -> dict[str, Any]:
        """Read a durable decision's rendering and its canonical parts.

        Without ``max_part_bytes`` the rendering is one part. Returns the
        rendering, its renderer and subject digest, and ``"parts"``, each
        with its index, count and digest. Needs a Meerkat 0.9.11 or newer
        server: an older one answers method not found (``-32601``), raised
        as a :class:`MeerkatError` that names the method.
        """
        params: dict[str, Any] = {"decision_id": decision_id}
        if max_part_bytes is not None:
            params["max_part_bytes"] = max_part_bytes
        with _decision_method_served("decision/rendering"):
            return await self._request("decision/rendering", params)

    async def present_decision(
        self,
        decision_id: str,
        presentation: DecisionPresentationRequest | dict[str, Any],
    ) -> dict[str, Any]:
        """Record what a host presenter showed of a durable decision.

        ``presentation`` names the ``audience`` (``{"kind": "approver",
        "approver_id": ...}`` or ``{"kind": "reviewer", "reviewer": ...}``),
        the ``subject_digest`` shown, the ``parts_shown``, the
        ``channel_ref`` and ``message_ref`` and the host clock reading
        ``at_ms``; a summary a surface with a size limit showed adds the
        ``link`` it carried (``{"reference": ..., "served_digest": ...}``).
        It counts only when it shows every canonical part, or its link
        served the held rendering, to the party that decides now.

        It is a mapping in that shape, or the generated
        ``DecisionPresentationRequest`` of ``meerkat.generated.types``, whose
        parts are ``WireCanonicalPart`` values and whose link is a
        ``WirePresentationLink``; its audience is a mapping in both forms. A
        mapping is sent as it is. The typed value is sent as the same
        request, with ``link`` and ``max_part_bytes`` left out when they are
        ``None``.

        Returns ``{"decision": {...}}``. Needs a Meerkat 0.9.11 or newer
        server: an older one answers method not found (``-32601``), raised
        as a :class:`MeerkatError` that names the method.
        """
        params: dict[str, Any] = {
            "decision_id": decision_id,
            "presentation": (
                _wire_value(presentation)
                if isinstance(presentation, DecisionPresentationRequest)
                else presentation
            ),
        }
        with _decision_method_served("decision/present"):
            return await self._request("decision/present", params)

    async def withdraw_decision(self, decision_id: str) -> dict[str, Any]:
        """Withdraw an open durable decision as the host.

        Returns ``{"decision": {...}}``; a decision no longer open is refused
        with the ``not_open`` decision refusal. Needs a Meerkat 0.9.11 or
        newer server: an older one answers method not found (``-32601``),
        raised as a :class:`MeerkatError` that names the method.
        """
        params: dict[str, Any] = {"decision_id": decision_id}
        with _decision_method_served("decision/withdraw"):
            return await self._request("decision/withdraw", params)

    async def list_artifacts(
        self, params: dict[str, Any] | None = None
    ) -> dict[str, Any]:
        return await self._request("artifact/list", params or {})

    async def get_artifact(self, params: ArtifactIdParams) -> dict[str, Any]:
        return await self._request("artifact/get", _wire_params(params))

    async def download_artifact(self, params: ArtifactDownloadParams) -> dict[str, Any]:
        return await self._request("artifact/download", _wire_params(params))

    async def latest_event_cursor(
        self, params: EventsLatestCursorParams
    ) -> dict[str, Any]:
        return await self._request("events/latest_cursor", _wire_params(params))

    async def list_events_since(self, params: EventsListSinceParams) -> dict[str, Any]:
        return await self._request("events/list_since", _wire_params(params))

    async def event_snapshot(self, params: EventsSnapshotParams) -> dict[str, Any]:
        return await self._request("events/snapshot", _wire_params(params))

    # -- Capabilities ------------------------------------------------------

    @property
    def capabilities(self) -> list[Capability]:
        """Runtime capabilities discovered during handshake."""
        return self._capabilities or []

    def has_capability(self, capability_id: str) -> bool:
        """Check if a capability is available."""
        if capability_id == "mob":
            return bool({"mob/create", "mob/list"} & self._methods)
        return any(c.id == capability_id and c.available for c in self.capabilities)

    def require_capability(self, capability_id: str) -> None:
        """Raise :class:`CapabilityUnavailableError` if a capability is missing."""
        if not self.has_capability(capability_id):
            raise CapabilityUnavailableError(
                "CAPABILITY_UNAVAILABLE",
                f"Capability '{capability_id}' is not available",
            )

    # -- Config ------------------------------------------------------------

    async def get_config(self) -> ConfigEnvelope:
        return await self._request("config/get", {})

    async def set_config(
        self,
        config: dict[str, Any],
        *,
        expected_generation: int | None = None,
    ) -> ConfigWriteResult:
        params: ConfigSetParams = {"config": config}
        if expected_generation is not None:
            params["expected_generation"] = expected_generation
        return await self._request("config/set", params)

    async def patch_config(
        self,
        patch: dict[str, Any],
        *,
        expected_generation: int | None = None,
    ) -> ConfigWriteResult:
        params: ConfigPatchParams | dict[str, Any] = {"patch": patch}
        if expected_generation is not None:
            params["expected_generation"] = expected_generation
        return await self._request("config/patch", params)

    async def get_models_catalog(self) -> ModelsCatalogResponse:
        raw = await self._request("models/catalog", {})
        return self._parse_models_catalog(raw)

    async def create_schedule(self, request: CreateScheduleRequest) -> ScheduleRecord:
        """Create a schedule.

        The request may name ``expires_at_utc`` and ``overdue``; one that
        names neither is sent as before. An ``overdue`` value this SDK
        does not know is refused and nothing is sent.
        """
        raw = await self._request(
            "schedule/create", _schedule_write_params(request, "schedule/create")
        )
        return self._parse_schedule_record(raw, "Invalid schedule/create response")

    async def get_schedule(self, schedule_id: str) -> ScheduleRecord:
        raw = await self._request("schedule/get", {"schedule_id": schedule_id})
        return self._parse_schedule_record(raw, "Invalid schedule/get response")

    async def list_schedules(
        self,
        *,
        labels: dict[str, str] | None = None,
        limit: int | None = None,
        offset: int | None = None,
    ) -> ScheduleListResult:
        params: dict[str, Any] = {}
        if labels is not None:
            params["labels"] = labels
        if limit is not None:
            params["limit"] = limit
        if offset is not None:
            params["offset"] = offset
        raw = await self._request("schedule/list", params)
        raw = self._require_dict(raw, "response", "Invalid schedule/list response")
        return {
            "schedules": [
                self._parse_schedule_record(
                    self._require_dict(
                        schedule,
                        f"schedules[{index}]",
                        "Invalid schedule/list response",
                    ),
                    f"Invalid schedule/list response schedules[{index}]",
                )
                for index, schedule in enumerate(
                    self._require_present_list_field(
                        raw, "schedules", "Invalid schedule/list response"
                    )
                )
            ],
        }

    async def update_schedule(self, request: UpdateScheduleParams) -> ScheduleRecord:
        """Update a schedule.

        The update may name ``expires_at_utc`` and ``overdue``; a member
        left out keeps what the schedule has. A dataclass member that is
        ``None`` is left out, so to remove the expiry pass the update as
        a mapping with ``"expires_at_utc": None``. An ``overdue`` value
        this SDK does not know is refused and nothing is sent.
        """
        raw = await self._request(
            "schedule/update", _schedule_write_params(request, "schedule/update")
        )
        return self._parse_schedule_record(raw, "Invalid schedule/update response")

    async def pause_schedule(self, schedule_id: str) -> ScheduleRecord:
        raw = await self._request("schedule/pause", {"schedule_id": schedule_id})
        return self._parse_schedule_record(raw, "Invalid schedule/pause response")

    async def resume_schedule(self, schedule_id: str) -> ScheduleRecord:
        raw = await self._request("schedule/resume", {"schedule_id": schedule_id})
        return self._parse_schedule_record(raw, "Invalid schedule/resume response")

    async def delete_schedule(self, schedule_id: str) -> ScheduleRecord:
        raw = await self._request("schedule/delete", {"schedule_id": schedule_id})
        return self._parse_schedule_record(raw, "Invalid schedule/delete response")

    async def list_schedule_occurrences(
        self,
        schedule_id: str,
        *,
        include_terminal: bool | None = None,
    ) -> ScheduleOccurrencesResult:
        params: dict[str, Any] = {"schedule_id": schedule_id}
        if include_terminal is not None:
            params["include_terminal"] = include_terminal
        raw = await self._request("schedule/occurrences", params)
        raw = self._require_dict(
            raw, "response", "Invalid schedule/occurrences response"
        )
        return {
            "occurrences": [
                self._parse_schedule_occurrence(
                    self._require_dict(
                        occurrence,
                        f"occurrences[{index}]",
                        "Invalid schedule/occurrences response",
                    ),
                    f"Invalid schedule/occurrences response occurrences[{index}]",
                )
                for index, occurrence in enumerate(
                    self._require_present_list_field(
                        raw, "occurrences", "Invalid schedule/occurrences response"
                    )
                )
            ],
        }

    async def list_schedule_tools(self) -> ScheduleToolsResult:
        raw = await self._request("schedule/tools", {})
        raw = self._require_dict(raw, "response", "Invalid schedule/tools response")
        return {
            "tools": [
                self._require_dict(
                    tool, f"tools[{index}]", "Invalid schedule/tools response"
                )
                for index, tool in enumerate(
                    self._require_present_list_field(
                        raw, "tools", "Invalid schedule/tools response"
                    )
                )
            ]
        }

    async def call_schedule_tool(
        self, request: ScheduleToolCallParams
    ) -> dict[str, Any]:
        return await self._request("schedule/call", _wire_params(request))

    async def get_workgraph_item(
        self,
        item_id: str,
        *,
        realm_id: str | None = None,
        namespace: str | None = None,
    ) -> WorkItem:
        params = WorkGraphIdParams(
            id=item_id,
            realm_id=realm_id,
            namespace=namespace,
        )
        raw = await self._request("workgraph/get", _wire_params(params))
        return WorkItem.from_wire(raw)

    async def list_workgraph_items(
        self,
        filter: WorkItemFilter | None = None,
    ) -> WorkItemsResult:
        raw = await self._request("workgraph/list", _wire_params(filter or {}))
        return WorkItemsResult(
            items=[
                WorkItem.from_wire(item)
                for item in MeerkatClient._require_list_field(
                    raw, "items", "Invalid workgraph/list response"
                )
            ]
        )

    async def list_ready_workgraph_items(
        self,
        filter: ReadyWorkFilter | None = None,
    ) -> WorkItemsResult:
        raw = await self._request("workgraph/ready", _wire_params(filter or {}))
        return WorkItemsResult(
            items=[
                WorkItem.from_wire(item)
                for item in MeerkatClient._require_list_field(
                    raw, "items", "Invalid workgraph/ready response"
                )
            ]
        )

    async def get_workgraph_snapshot(
        self,
        filter: WorkGraphSnapshotFilter | None = None,
    ) -> WorkGraphSnapshot:
        raw = await self._request("workgraph/snapshot", _wire_params(filter or {}))
        return WorkGraphSnapshot.from_wire(raw)

    async def list_workgraph_events(
        self,
        filter: WorkGraphEventFilter | None = None,
    ) -> WorkEventsResult:
        raw = await self._request("workgraph/events", _wire_params(filter or {}))
        return WorkEventsResult(
            events=[
                WorkGraphEvent.from_wire(event)
                for event in MeerkatClient._require_list_field(
                    raw, "events", "Invalid workgraph/events response"
                )
            ]
        )

    async def list_workgraph_event_records(
        self,
        filter: WorkGraphEventFilter | None = None,
    ) -> WorkGraphFeedPage:
        """Read WorkGraph events with what the store recorded beside each.

        The same ``workgraph/events`` method that
        :meth:`list_workgraph_events` reads, answered as a page of
        :class:`WorkGraphEventRecord`: an event's own members with its
        ``actor`` (the host's key of the caller whose call wrote it) and,
        for an update that changed the item's labels, its
        ``previous_labels``. Both are ``None`` where nothing was recorded,
        and on every event of a server that predates them.
        """
        raw = await self._request("workgraph/events", _wire_params(filter or {}))
        return WorkGraphFeedPage.from_wire(raw)

    async def get_workgraph_goal_status(
        self, params: GoalStatusRequest
    ) -> GoalStatusResult:
        raw = await self._request("workgraph/goal/status", _wire_params(params))
        return GoalStatusResult.from_wire(raw)

    async def list_workgraph_attention(
        self,
        params: AttentionListRequest | None = None,
    ) -> AttentionListResult:
        raw = await self._request(
            "workgraph/attention/list", _wire_params(params or {})
        )
        return AttentionListResult.from_wire(raw)

    async def list_workgraph_waits(
        self,
        params: WorkWaitStatusRequest | None = None,
    ) -> WorkWaitStatusPage:
        """Read how WorkGraph waits and their wakes stand.

        With no params the answer lists, newest first, the waits that are
        still waiting and the waits that owe a wake. ``waiter`` keeps the
        waits of one waiter, ``item_id`` the waits on one item and
        ``owed_only`` the waits that owe a wake. A wait that ended and owes
        nothing is read by its ``wait_id``. A row holds the wait's own
        facts: what it waits for, its deadline, how it stands, and how each
        of its two wakes stands.
        """
        raw = await self._request("workgraph/waits", _wire_params(params or {}))
        return WorkWaitStatusPage.from_wire(raw)

    async def get_workgraph_order(self, order_id: str) -> WorkOrderRead:
        """Read one work order, as the party the host bound may have it.

        The RPC serves order reads only, each made for the party the HOST
        bound on the server's WorkGraph service; no request names the party.
        It is served where a host binds one (a gateway's own authenticated
        door, a mob host for its members): a plain ``rkat-rpc`` binds none
        and refuses ``actor_required``. An order the party is no party of is
        refused ``order_not_found``, exactly as one that does not exist
        (an operator the host marked reads any one order by its id).
        :func:`meerkat.work_order_refusal` reads the typed refusal from the
        raised :class:`MeerkatError`.

        The order's ``state`` and ``kind`` and each party's ``kind`` are
        closed: a value this SDK does not know fails the read
        (``INVALID_RESPONSE``). A decision carries the key and digest of its
        input only where the reader made that input.
        """
        params = WorkOrderIdParams(order_id=order_id)
        raw = await self._request("workgraph/orders/get", _wire_params(params))
        return parse_work_order(raw)

    async def list_workgraph_orders(
        self,
        filter: WorkOrderFilter | None = None,
    ) -> WorkOrdersResult:
        """List one page of the bound party's work orders that ``filter``
        selects, newest first.

        Only orders the party the host bound is a party of are ever listed,
        whatever the filter names; ``mine`` narrows them to the part it plays
        (``acceptor``, ``offerer`` or ``holder``). ``next_cursor`` is set
        while orders remain after the page: pass it back as the filter's
        ``cursor``. Served where a host binds a party, as
        :meth:`get_workgraph_order`: a plain ``rkat-rpc`` refuses
        ``actor_required``. Each order is read as that method reads it.
        """
        raw = await self._request("workgraph/orders/list", _wire_params(filter or {}))
        return parse_work_orders_result(raw)

    async def mcp_add(
        self,
        session_id: str,
        server_config: McpServerConfig,
        *,
        persisted: bool = False,
    ) -> McpLiveOpResponse:
        raw = await self._request(
            "mcp/add",
            {
                "session_id": session_id,
                "server_config": server_config,
                "persisted": persisted,
            },
        )
        return self._parse_mcp_live_response(raw)

    async def mcp_remove(
        self,
        session_id: str,
        server_name: str,
        *,
        persisted: bool = False,
    ) -> McpLiveOpResponse:
        raw = await self._request(
            "mcp/remove",
            {
                "session_id": session_id,
                "server_name": server_name,
                "persisted": persisted,
            },
        )
        return self._parse_mcp_live_response(raw)

    async def mcp_reload(
        self,
        session_id: str,
        *,
        server_name: str | None = None,
        persisted: bool = False,
    ) -> McpLiveOpResponse:
        payload: dict[str, Any] = {
            "session_id": session_id,
            "persisted": persisted,
        }
        if server_name is not None:
            payload["server_name"] = server_name
        raw = await self._request("mcp/reload", payload)
        return self._parse_mcp_live_response(raw)

    # -- Skills -------------------------------------------------------------

    @staticmethod
    def _parse_mcp_live_response(raw: dict[str, Any]) -> McpLiveOpResponse:
        session_id = raw.get("session_id")
        operation = raw.get("operation")
        status = raw.get("status")
        persisted = raw.get("persisted")
        if not isinstance(session_id, str) or not session_id:
            raise MeerkatError(
                "INVALID_RESPONSE", "Invalid mcp response: missing session_id"
            )
        if operation not in {"add", "remove", "reload"}:
            raise MeerkatError(
                "INVALID_RESPONSE", "Invalid mcp response: invalid operation"
            )
        if not isinstance(status, str) or not status:
            raise MeerkatError(
                "INVALID_RESPONSE", "Invalid mcp response: missing status"
            )
        if not isinstance(persisted, bool):
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mcp response: persisted must be boolean",
            )
        return McpLiveOpResponse(**raw)

    async def list_skills(self) -> list[SkillEntry]:
        result = await self._request("skills/list", {})
        context = "Invalid skills/list response"
        skills = result.get("skills") if isinstance(result, dict) else None
        if not isinstance(skills, list):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: skills must be a list")
        envelope = SkillListResponse(
            skills=[
                MeerkatClient._parse_skill_entry(entry, context) for entry in skills
            ]
        )
        return envelope.skills

    @staticmethod
    def _parse_skill_entry(entry: Any, context: str) -> SkillEntry:
        if not isinstance(entry, dict):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: skill entry must be an object"
            )
        name = MeerkatClient._require_string_field(entry, "name", context)
        description = entry.get("description")
        if not isinstance(description, str):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: description must be a string"
            )
        scope = entry.get("scope")
        if scope not in ("builtin", "project", "user"):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: scope must be a skill scope"
            )
        is_active = entry.get("is_active")
        if not isinstance(is_active, bool):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: is_active must be a boolean"
            )
        shadowed_by_raw = entry.get("shadowed_by")
        return SkillEntry(
            key=MeerkatClient._parse_wire_skill_key(entry.get("key"), context),
            name=name,
            description=description,
            scope=scope,
            source=MeerkatClient._parse_skill_source_provenance(
                entry.get("source"), context
            ),
            is_active=is_active,
            shadowed_by=MeerkatClient._parse_skill_source_provenance(
                shadowed_by_raw, context
            )
            if shadowed_by_raw is not None
            else None,
        )

    @staticmethod
    def _parse_wire_skill_key(value: Any, context: str) -> WireSkillKey:
        if not isinstance(value, dict):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: skill key must be an object"
            )
        return WireSkillKey(
            source_uuid=MeerkatClient._require_string_field(
                value, "source_uuid", context
            ),
            skill_name=MeerkatClient._require_string_field(
                value, "skill_name", context
            ),
        )

    @staticmethod
    def _parse_skill_source_provenance(
        value: Any, context: str
    ) -> SkillSourceProvenance:
        if not isinstance(value, dict):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: skill source must be an object"
            )
        kwargs: dict[str, Any] = {
            "source_uuid": MeerkatClient._require_string_field(
                value, "source_uuid", context
            ),
            "display_name": MeerkatClient._require_string_field(
                value, "display_name", context
            ),
            "transport_kind": MeerkatClient._require_string_field(
                value, "transport_kind", context
            ),
            "fingerprint": MeerkatClient._require_string_field(
                value, "fingerprint", context
            ),
        }
        if "status" in value:
            status = value.get("status")
            if not isinstance(status, str):
                raise MeerkatError(
                    "INVALID_RESPONSE", f"{context}: status must be a string"
                )
            kwargs["status"] = status
        return SkillSourceProvenance(**kwargs)

    async def subscribe_session_events(self, session_id: str) -> EventSubscription:
        return await self._open_event_subscription(
            "session/stream_open",
            {"session_id": session_id},
            "session/stream_close",
            self._parse_agent_event_envelope,
        )

    async def create_mob(
        self,
        *,
        definition: MobDefinitionInput | dict[str, Any],
    ) -> Mob:
        self.require_capability("mob")
        result = await self._request(
            "mob/create", {"definition": _wire_params(definition)}
        )
        return Mob(
            self,
            self._require_string_field(result, "mob_id", "Invalid mob/create response"),
            claim_token=self._require_string_field(
                result, "claim_token", "Invalid mob/create response"
            ),
        )

    def mob(self, mob_id: str) -> Mob:
        return Mob(self, mob_id)

    async def list_mobs(self) -> list[dict[str, Any]]:
        """List the managed mobs, one ``mob/list`` row each.

        A row's ``failure`` present means the mob's actor has stopped;
        ``status`` is the last machine phase. A persisted mob whose store did
        not restore is not listed here: see :meth:`list_quarantined_mobs`.
        """
        self.require_capability("mob")
        result = await self._request("mob/list", {})
        mobs = self._require_present_list_field(
            result, "mobs", "Invalid mob/list response"
        )
        parsed: list[dict[str, Any]] = []
        for idx, mob in enumerate(mobs):
            entry = self._require_dict(mob, f"mobs[{idx}]", "Invalid mob/list response")
            self._require_string_field(entry, "mob_id", "Invalid mob/list response")
            parsed.append(entry)
        return parsed

    async def list_quarantined_mobs(self) -> list[dict[str, Any]]:
        """List the persisted mobs whose stores did not restore, one
        ``mob/list`` ``quarantined`` row each.

        A quarantined mob's store is kept exactly as found and no actor runs
        for it; every call that addresses its id answers the
        ``mob_quarantined`` refusal (read it with
        :func:`meerkat.mob_quarantined`). A row carries ``mob_id``, ``class``
        (``"store_unavailable"``, ``"store_unreadable"`` or
        ``"resume_refused"``; a class this SDK does not know is kept as
        sent), ``retryable``, ``retrying``, ``attempts``, ``message`` and the
        refusal's ``code`` and ``structured_data``. Re-attempt a restore
        after a repair with :meth:`mob_restore_retry`. Empty when every
        store restored.
        """
        self.require_capability("mob")
        result = await self._request("mob/list", {})
        context = "Invalid mob/list response"
        rows = self._require_list_field(result, "quarantined", context)
        parsed: list[dict[str, Any]] = []
        for idx, row in enumerate(rows):
            entry = self._require_dict(row, f"quarantined[{idx}]", context)
            self._require_string_field(entry, "mob_id", context)
            self._require_string_field(entry, "class", context)
            self._require_bool_field(entry, "retryable", context)
            parsed.append(entry)
        return parsed

    async def mob_restore_retry(self, mob_id: str) -> MobRestoreRetryResult:
        """Re-attempt the restore of a quarantined persisted mob, for
        example after its store was repaired.

        Wraps the ``mob/restore_retry`` RPC. Answers ``{mob_id, outcome}``
        with ``outcome`` ``"restored"`` (the mob is managed again),
        ``"held"`` (a child mob held until its owner resolves),
        ``"settled"`` (the store held no mob any more) or
        ``"not_quarantined"``. A re-attempt that fails raises the
        ``mob_quarantined`` refusal again (read it with
        :func:`meerkat.mob_quarantined`), and the mob stays listed by
        :meth:`list_quarantined_mobs` with its attempts counted.
        """
        return await self._request("mob/restore_retry", {"mob_id": mob_id})

    async def mob_standing(self, mob_id: str) -> MobStandingResult:
        """Where a mob stands.

        Wraps the ``mob/standing`` RPC. Answers ``{mob_id, standing,
        reason?, causes?, counts?, composed?}``. For a served mob ``standing`` is
        ``"busy"``, ``"idle"``, ``"finished"`` (``reason`` ``"completed"``
        or ``"destroyed"``), ``"closed"`` (``reason`` says why admission
        closed; closed is not finished), ``"stopped"`` or ``"unknown"``.
        ``"idle"`` is said only on evidence: nothing is in flight and
        every piece of evidence the observation reads was read, found
        nothing and held still. A quiet running mob whose evidence was not
        all read answers ``"unknown"``, and ``causes`` names each piece
        that could not be read, could not be validated or was lost.
        ``counts`` are the idle close's four counts, as diagnostics: all
        four at zero is not by itself idle. A mob that is not served
        answers why (``"dormant"``, ``"loading"``, ``"unloading"``,
        ``"held"``, ``"quarantined"``, ``"changed"``,
        ``"set_incomplete"``, ``"absent"``) without counts;
        the read loads nothing. A mob whose actor does not answer within
        the server's bound answers ``"unknown"`` with the cause
        ``"observation_timed_out"``. While a member of the mob owns a mob
        with members of its own, the mob by itself answers ``"unknown"``
        with the cause ``"owned_mob_members_unread"``; the host reads the
        mob together with the mobs its members own or created and, when
        it could read them all, answers ``"idle"`` when they are all
        quiet and nothing moved while they were read, or ``"busy"`` when
        one of them is working. Such an answer carries ``composed``,
        with what the mob said by itself (``own_standing``,
        ``own_causes``), and its ``counts`` are still the mob's own. An
        answer without ``composed`` is the mob's own, with one
        exception: ``"unknown"`` with ``"owned_mob_members_unread"`` is
        also the host's word when the mob by itself reads idle and a
        mob one of its members created could not be read with it (it is
        not loaded, for one). Read the causes of
        an answer from its own ``causes``: a composed answer has none,
        and ``composed["own_causes"]`` are what the mob said by itself,
        not a reason why the answer is unknown. The three vocabularies
        may grow: a word this SDK does not know is returned as sent;
        treat it as unknown, never as idle, with or without
        ``composed``. Needs the console owner, as ``mob/list`` does.
        """
        return await self._request("mob/standing", {"mob_id": mob_id})

    async def mob_status(self, mob_id: str) -> dict[str, Any]:
        result = await self._request("mob/status", {"mob_id": mob_id})
        raw_status = result.get("status")
        if isinstance(raw_status, str) and raw_status:
            status = raw_status
        elif isinstance(raw_status, dict) and raw_status:
            status = next(iter(raw_status))
        else:
            raise MeerkatError(
                "INVALID_RESPONSE", "Invalid mob/status response: missing status"
            )
        return {"mob_id": str(result.get("mob_id", mob_id)), "status": status}

    async def list_mob_members(self, mob_id: str) -> list[MobMember]:
        result = await self._request("mob/members", {"mob_id": mob_id})
        members = self._require_list_field(
            result, "members", "Invalid mob/members response"
        )
        normalized: list[MobMember] = []
        for entry in members:
            if not isinstance(entry, dict):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/members response: member entry must be an object",
                )
            member_ref = entry.get("member_ref")
            if not isinstance(member_ref, str) or not member_ref:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/members response: entry missing member_ref",
                )
            agent_identity = entry.get("agent_identity")
            if not isinstance(agent_identity, str) or not agent_identity:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/members response: entry missing agent_identity",
                )
            role = entry.get("role")
            if not isinstance(role, str) or not role:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/members response: entry missing role",
                )
            normalized.append(
                {
                    "agent_identity": agent_identity,
                    "member_ref": member_ref,
                    "profile": role,
                    **(
                        {"peer_id": str(entry["peer_id"])}
                        if entry.get("peer_id") is not None
                        else {}
                    ),
                    **(
                        {"external_peer_specs": entry["external_peer_specs"]}
                        if isinstance(entry.get("external_peer_specs"), dict)
                        else {}
                    ),
                    **(
                        {"runtime_mode": str(entry["runtime_mode"])}
                        if entry.get("runtime_mode") is not None
                        else {}
                    ),
                    **(
                        {"wired_to": [str(peer) for peer in entry["wired_to"]]}
                        if isinstance(entry.get("wired_to"), list)
                        else {}
                    ),
                    **(
                        {
                            "labels": {
                                str(key): str(value)
                                for key, value in entry["labels"].items()
                            }
                        }
                        if isinstance(entry.get("labels"), dict)
                        else {}
                    ),
                    **(
                        {"status": str(entry["status"])}
                        if entry.get("status") is not None
                        else {}
                    ),
                    **(
                        {"error": str(entry["error"])}
                        if entry.get("error") is not None
                        else {}
                    ),
                    **(
                        {"is_final": bool(entry["is_final"])}
                        if entry.get("is_final") is not None
                        else {}
                    ),
                    **(
                        {"kickoff": entry["kickoff"]}
                        if isinstance(entry.get("kickoff"), dict)
                        else {}
                    ),
                }
            )
        return normalized

    async def send_mob_member_content(
        self,
        mob_id: str,
        agent_identity: str,
        content: str | list[dict[str, Any]],
        *,
        handling_mode: Literal["queue", "steer"] = "queue",
        render_metadata: RenderMetadata | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any]:
        """Send content to a mob member.

        With ``idempotency_key`` the send is deduplicated for the member
        identity (it survives a respawn and a re-creation of the mob under
        the same id; keys never expire) and committed as a member
        continuation. The answer then carries ``continuation``: a receipt and
        a delivery status, not a turn. ``delivery_id`` and ``committed_at_ms``
        repeat on every replay; ``status`` may advance (``pending``,
        ``admitted`` with ``session_id`` and ``input_id``, ``stranded`` or
        ``refused``). ``admitted`` means queued in that session; follow it with
        ``session/input_status``. ``stranded`` is final: resend under a new
        key. A ``pending`` that survives a server restart is not proof of loss;
        do not resend it under a new key. A keyed send is admitted with system
        origin, is ordered only among keyed sends, refuses ``render_metadata``,
        is refused on a governed runtime, and needs a server contract of 0.9.5
        or later.

        An unkeyed send answers ``admission`` (``session_id`` and
        ``input_id``) when the member's runtime admitted it before the send
        answered: match ``input_id`` against
        ``boundary_append_applied.input_id`` and
        ``boundary_appends_discarded.input_ids``, or follow it with
        ``session/input_status``. It is absent for a keyed send, when the
        answer precedes runtime admission (an autonomous member's inbox
        delivery), for a member not served by a local runtime, and from a
        server older than contract 0.9.12.
        """
        params: dict[str, Any] = {
            "mob_id": mob_id,
            "agent_identity": agent_identity,
            "content": content,
            "handling_mode": handling_mode,
            "render_metadata": render_metadata,
        }
        if idempotency_key is not None:
            self._require_caller_idempotency_key_support()
            params["idempotency_key"] = idempotency_key
        result = await self._request("mob/member_send", params)
        member_ref = result.get("member_ref")
        if not isinstance(member_ref, str) or not member_ref:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/member_send response: missing member_ref",
            )
        receipt_handling_mode = result.get("handling_mode")
        resolved_mob_id = result.get("mob_id")
        if not isinstance(resolved_mob_id, str) or not resolved_mob_id:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/member_send response: missing mob_id",
            )
        if resolved_mob_id != mob_id:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/member_send response: mob_id mismatch",
            )
        resolved_identity = result.get("agent_identity")
        if not isinstance(resolved_identity, str) or not resolved_identity:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/member_send response: missing agent_identity",
            )
        receipt: dict[str, Any] = {
            "mob_id": resolved_mob_id,
            "agent_identity": resolved_identity,
            "member_ref": member_ref,
            "handling_mode": self._parse_wire_handling_mode(
                receipt_handling_mode,
                "Invalid mob/member_send response: invalid handling_mode",
            ),
        }
        continuation = result.get("continuation")
        if continuation is not None:
            receipt["continuation"] = self._parse_member_send_continuation(continuation)
        elif idempotency_key is not None:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/member_send response: a keyed send answers its continuation",
            )
        admission = result.get("admission")
        if admission is not None:
            receipt["admission"] = self._parse_member_send_admission(admission)
        return receipt

    @staticmethod
    def _parse_member_send_admission(raw: Any) -> dict[str, str]:
        context = "Invalid mob/member_send response: invalid admission"
        if not isinstance(raw, dict):
            raise MeerkatError("INVALID_RESPONSE", context)
        session_id = raw.get("session_id")
        input_id = raw.get("input_id")
        if (
            not isinstance(session_id, str)
            or not session_id
            or not isinstance(input_id, str)
            or not input_id
        ):
            raise MeerkatError("INVALID_RESPONSE", context)
        return {"session_id": session_id, "input_id": input_id}

    @staticmethod
    def _parse_member_send_continuation(raw: Any) -> dict[str, Any]:
        context = "Invalid mob/member_send response: invalid continuation"
        if not isinstance(raw, dict):
            raise MeerkatError("INVALID_RESPONSE", context)
        delivery_id = raw.get("delivery_id")
        committed_at_ms = raw.get("committed_at_ms")
        status = raw.get("status")
        if (
            not isinstance(delivery_id, str)
            or not delivery_id
            or isinstance(committed_at_ms, bool)
            or not isinstance(committed_at_ms, int)
            or not isinstance(status, dict)
        ):
            raise MeerkatError("INVALID_RESPONSE", context)
        state = status.get("state")
        parsed: dict[str, Any] = {"state": state}
        if state == "admitted":
            session_id = status.get("session_id")
            input_id = status.get("input_id")
            if not isinstance(session_id, str) or not isinstance(input_id, str):
                raise MeerkatError("INVALID_RESPONSE", context)
            parsed["session_id"] = session_id
            parsed["input_id"] = input_id
        elif state == "refused":
            reason = status.get("reason")
            if not isinstance(reason, str):
                raise MeerkatError("INVALID_RESPONSE", context)
            parsed["reason"] = reason
        elif state not in ("pending", "stranded"):
            raise MeerkatError("INVALID_RESPONSE", context)
        return {
            "delivery_id": delivery_id,
            "committed_at_ms": committed_at_ms,
            "status": parsed,
        }

    async def spawn_mob_member(
        self,
        mob_id: str,
        *,
        profile: str,
        agent_identity: str,
        initial_message: WireContentInput | None = None,
        runtime_mode: WireMobRuntimeMode | None = None,
        backend: WireMobBackendKind | None = None,
        labels: dict[str, str] | None = None,
        context: dict[str, Any] | None = None,
        additional_instructions: list[str] | None = None,
        placement: str | None = None,
        binding: WireRuntimeBinding | dict[str, Any] | None = None,
        shell_env: dict[str, str] | None = None,
        auto_wire_parent: bool | None = None,
        launch_mode: WireMemberLaunchMode | dict[str, Any] | None = None,
        tool_access_policy: WireToolAccessPolicy | dict[str, Any] | None = None,
        inherited_tool_filter: WireToolFilter | dict[str, list[str]] | None = None,
        override_profile: WireMobProfile | dict[str, Any] | None = None,
        model_override: str | None = None,
        auth_binding: WireAuthBindingRef | dict[str, str] | None = None,
        kickoff_notices: WireMobKickoffNotices | None = None,
    ) -> MobSpawnResult:
        """Spawn a member of a mob.

        ``kickoff_notices`` says whether the phases of the member's kickoff
        are told to its wired peers: ``"wired_peers"`` (what a spawn that
        leaves it ``None`` does, as before) or ``"off"``. With ``"off"`` no
        peer is sent a kickoff notice; the first message is still recorded
        with the membership and run once, and the member's own status holds
        the kickoff's phase. A server older than this member refuses a
        request that states it.
        """
        params: dict[str, Any] = {
            "mob_id": mob_id,
            "profile": profile,
            "agent_identity": agent_identity,
            "initial_message": _wire_value(initial_message),
            "runtime_mode": runtime_mode,
            "backend": backend,
            "labels": _wire_value(labels),
            "context": _wire_value(context),
            "additional_instructions": _wire_value(additional_instructions),
        }
        for key, value in {
            "placement": placement,
            "binding": binding,
            "shell_env": shell_env,
            "auto_wire_parent": auto_wire_parent,
            "launch_mode": launch_mode,
            "tool_access_policy": tool_access_policy,
            "inherited_tool_filter": inherited_tool_filter,
            "override_profile": override_profile,
            "model_override": model_override,
            "auth_binding": auth_binding,
            "kickoff_notices": kickoff_notices,
        }.items():
            if value is not None:
                params[key] = _wire_value(value)
        result = await self._request("mob/spawn", params)
        resolved_identity = result.get("agent_identity")
        if not isinstance(resolved_identity, str) or not resolved_identity:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/spawn response: missing agent_identity",
            )
        member_ref = result.get("member_ref")
        if not isinstance(member_ref, str) or not member_ref:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/spawn response: missing member_ref",
            )
        resolved_mob_id = result.get("mob_id")
        if not isinstance(resolved_mob_id, str) or not resolved_mob_id:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/spawn response: missing mob_id",
            )
        return {
            "mob_id": resolved_mob_id,
            "agent_identity": resolved_identity,
            "member_ref": member_ref,
        }

    async def spawn_mob_members(
        self,
        mob_id: str,
        specs: list[MobSpawnSpec],
    ) -> MobSpawnManyResult:
        params = MobSpawnManyParams(
            mob_id=mob_id,
            specs=[MobSpawnSpecParams(**_wire_value(spec)) for spec in specs],
        )
        result: MobSpawnManyResult | dict[str, Any] = await self._request(
            "mob/spawn_many",
            _wire_value(params),
        )
        if isinstance(result, MobSpawnManyResult):  # pragma: no cover - typing aid
            return result
        entries = result.get("results")
        if not isinstance(entries, list):
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/spawn_many response: results must be a list",
            )

        normalized: list[MobSpawnManyResultEntry] = []
        for entry in entries:
            if not isinstance(entry, dict):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/spawn_many response: malformed result entry",
                )
            entry_keys = set(entry.keys())
            if entry_keys - {"status", "result"} or any(
                key in entry for key in ("ok", "error", "agent_identity", "member_ref")
            ):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/spawn_many response: legacy result carrier fields are not allowed",
                )
            status = entry.get("status")
            payload = entry.get("result")
            if status not in ("spawned", "failed"):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/spawn_many response: invalid result status",
                )
            if not isinstance(payload, dict):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/spawn_many response: missing result payload",
                )
            if status == "spawned":
                if set(payload.keys()) - {"agent_identity", "member_ref"}:
                    raise MeerkatError(
                        "INVALID_RESPONSE",
                        "Invalid mob/spawn_many response: spawned result has unknown fields",
                    )
                agent_identity = payload.get("agent_identity")
                member_ref = payload.get("member_ref")
                if not isinstance(agent_identity, str) or not agent_identity:
                    raise MeerkatError(
                        "INVALID_RESPONSE",
                        "Invalid mob/spawn_many response: spawned result missing agent_identity",
                    )
                if not isinstance(member_ref, str) or not member_ref:
                    raise MeerkatError(
                        "INVALID_RESPONSE",
                        "Invalid mob/spawn_many response: spawned result missing member_ref",
                    )
                normalized.append(
                    MobSpawnManyResultEntry(
                        status="spawned",
                        result=MobSpawnManySpawnedResult(
                            agent_identity=agent_identity,
                            member_ref=member_ref,
                        ),
                    )
                )
                continue

            if set(payload.keys()) - {"cause", "message", "structured_data"}:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/spawn_many response: failed result has unknown fields",
                )
            cause = payload.get("cause")
            if (
                not isinstance(cause, str)
                or cause not in _MOB_SPAWN_MANY_FAILURE_CAUSES
            ):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/spawn_many response: failed result has invalid cause",
                )
            message = payload.get("message")
            if not isinstance(message, str) or not message:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/spawn_many response: failed result missing message",
                )
            structured_data = payload.get("structured_data")
            normalized.append(
                MobSpawnManyResultEntry(
                    status="failed",
                    result=MobSpawnManyFailedResult(
                        cause=cause,
                        message=message,
                        structured_data=structured_data,
                    ),
                )
            )
        return MobSpawnManyResult(results=normalized)

    async def read_mob_events(
        self,
        mob_id: str,
        *,
        after_cursor: int = 0,
        limit: int = 100,
    ) -> MobEventsResult:
        raw = await self._request(
            "mob/events",
            {
                "mob_id": mob_id,
                "after_cursor": after_cursor,
                "limit": limit,
            },
        )
        if not isinstance(raw, dict):
            raise MeerkatError(
                "INVALID_RESPONSE", "Invalid mob/events response: expected object"
            )
        return {
            "events": MeerkatClient._require_present_list_field(
                raw, "events", "Invalid mob/events response"
            )
        }

    async def mob_ingress_interaction(
        self, params: MobIngressInteractionParams
    ) -> dict[str, Any]:
        return await self._request("mob/ingress_interaction", _wire_params(params))

    async def retire_mob_member(self, mob_id: str, agent_identity: str) -> None:
        await self._request(
            "mob/retire", {"mob_id": mob_id, "agent_identity": agent_identity}
        )

    async def retire_mob_member_with_result(
        self, mob_id: str, agent_identity: str
    ) -> MobRetireMemberResult:
        """Retire a mob member (`mob/retire`) and return the answer.

        :meth:`retire_mob_member` makes the same call and returns nothing.

        ``reporting_members`` of the answer names the members whose
        dispatched work reported to the retired member's session (members it
        seated with its member tools). Their dispatches are refused until the
        host releases each (:meth:`release_mob_member`); the retire released
        none of them. Only members of mobs the caller may list are named.
        """
        result = await self._request(
            "mob/retire", {"mob_id": mob_id, "agent_identity": agent_identity}
        )
        context = "Invalid mob/retire response"
        retired = result.get("retired")
        if not isinstance(retired, bool):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: missing retired")
        return MobRetireMemberResult(
            retired=retired,
            reporting_members=self._parse_mob_reporting_members(result, context),
        )

    async def release_mob_member(
        self,
        mob_id: str,
        agent_identity: str,
        expected_session_id: str | None = None,
    ) -> MobReleaseMemberResult:
        """Release an idle member's live session in the host process
        (`mob/release_member`).

        The member stays seated on its session, generation and fence, and
        its next delivery wakes it on that session, as its own operation
        owner. The member must be idle: one with work in flight is refused
        with a retryable error and nothing is interrupted.

        Without ``expected_session_id`` the call is the ordinary release of
        the member that holds the seat. With it the member is released only
        while it is on that session; otherwise the call releases nobody and
        does nothing else (``release`` is ``"stale"``).

        ``release`` of the answer says what the call did to the member:
        ``"released"`` (its live session was closed, or the release set out
        to close it and found it already gone or being closed by another
        call), ``"nothing_to_release"`` (it held nothing live, or the host
        closes no member) or ``"stale"``.
        ``session_id`` is that member's session, absent for ``"stale"`` and
        for a caller that may not list the mob.

        ``reporting_members`` names the members whose dispatched work
        reported to the released member's session. Their dispatches are
        refused until the host releases each of them too, after this member;
        this release released none of them. Only members of mobs the caller
        may list are named.

        ``mob_kept`` is true when this release recorded that the member's mob
        stands although the session of the member that created it is
        archived; such a mob is otherwise destroyed at the host's next start.
        ``keep_not_recorded`` is present when the call went on to that record
        and did not make it, with why (``reason``). It says what this call
        did not record, nothing of what a later start does. On a mob that is
        running the ordinary release made again records it.

        The words are read as the host sent them: a word this SDK does not
        know is passed on, never read as released or as kept.
        """
        params: dict[str, Any] = {"mob_id": mob_id, "agent_identity": agent_identity}
        if expected_session_id is not None:
            params["expected_session_id"] = expected_session_id
        result = await self._request("mob/release_member", params)
        context = "Invalid mob/release_member response"
        mob_kept = result.get("mob_kept", False)
        if not isinstance(mob_kept, bool):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: mob_kept is not a boolean")
        session_id = result.get("session_id")
        if session_id is not None and not isinstance(session_id, str):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: session_id is not a string")
        keep_not_recorded = None
        raw_keep = result.get("keep_not_recorded")
        if raw_keep is not None:
            if not isinstance(raw_keep, dict) or not isinstance(raw_keep.get("reason"), str):
                raise MeerkatError(
                    "INVALID_RESPONSE", f"{context}: keep_not_recorded carries no reason"
                )
            keep_not_recorded = MobKeepNotRecorded(reason=raw_keep["reason"])
        return MobReleaseMemberResult(
            mob_id=self._require_string_field(result, "mob_id", context),
            agent_identity=self._require_string_field(result, "agent_identity", context),
            release=self._require_string_field(result, "release", context),
            session_id=session_id,
            reporting_members=self._parse_mob_reporting_members(result, context),
            mob_kept=mob_kept,
            keep_not_recorded=keep_not_recorded,
        )

    async def respawn_mob_member(
        self,
        mob_id: str,
        agent_identity: str,
        initial_message: str | list[dict] | None = None,
    ) -> MobRespawnResult:
        result = await self._request(
            "mob/respawn",
            {
                "mob_id": mob_id,
                "agent_identity": agent_identity,
                "initial_message": initial_message,
            },
        )
        receipt = result.get("receipt")
        if isinstance(receipt, dict):
            member_ref = receipt.get("member_ref")
            if not isinstance(member_ref, str) or not member_ref:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/respawn response: receipt missing member_ref",
                )
            resolved_identity = receipt.get("identity")
            if not isinstance(resolved_identity, str) or not resolved_identity:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/respawn response: receipt missing identity",
                )
            result = dict(result)
            result["receipt"] = {
                "agent_identity": resolved_identity,
                "member_ref": member_ref,
            }
        return {
            "status": self._parse_wire_respawn_outcome(
                result.get("status"),
                "Invalid mob/respawn response: invalid status",
            ),
            "receipt": result["receipt"],
            **(
                {
                    "failed_peer_ids": [
                        str(peer_id) for peer_id in result["failed_peer_ids"]
                    ]
                }
                if isinstance(result.get("failed_peer_ids"), list)
                else {}
            ),
        }

    async def force_cancel_mob_member(self, mob_id: str, agent_identity: str) -> None:
        await self._request(
            "mob/force_cancel",
            {"mob_id": mob_id, "agent_identity": agent_identity},
        )

    async def grant_mob_scopes(
        self,
        mob_id: str,
        principal: str,
        scopes: list[MobControlScope],
        *,
        expires_at_ms: int | None = None,
    ) -> MobGrantRecord:
        """Replace a principal's control-scope grant and return its record."""
        params = MobGrantScopesParams(
            mob_id=mob_id,
            principal=principal,
            scopes=scopes,
            expires_at_ms=expires_at_ms,
        )
        result = await self._request("mob/grant_scopes", _wire_params(params))
        context = "Invalid mob/grant_scopes response"
        record = self._require_dict(result.get("record"), "record", context)
        return self._parse_mob_grant_record(record, context)

    async def revoke_mob_scopes(
        self,
        mob_id: str,
        principal: str,
        scopes: list[MobControlScope] | None = None,
    ) -> bool:
        """Revoke selected scopes, or the whole grant when scopes is omitted."""
        params = MobRevokeScopesParams(
            mob_id=mob_id,
            principal=principal,
            scopes=scopes,
        )
        result = await self._request("mob/revoke_scopes", _wire_params(params))
        return self._require_bool_field(
            result,
            "removed",
            "Invalid mob/revoke_scopes response",
        )

    async def list_mob_grants(self, mob_id: str) -> list[MobGrantRecord]:
        """List typed control-scope grants, including optional expiry metadata."""
        params = MobIdParams(mob_id=mob_id)
        result = await self._request("mob/grants", _wire_params(params))
        context = "Invalid mob/grants response"
        grants = self._require_present_list_field(result, "grants", context)
        return [
            self._parse_mob_grant_record(
                self._require_dict(record, f"grants[{index}]", context),
                f"{context}: grants[{index}]",
            )
            for index, record in enumerate(grants)
        ]

    async def mob_member_tool_declaration(
        self,
        mob_id: str,
        agent_identity: str,
    ) -> dict[str, Any]:
        """Read the durable member-tool declaration and fresh convergence."""
        params = MobMemberToolDeclarationParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
        )
        result = await self._request(
            "mob/member_tool_declaration",
            _wire_params(params),
        )
        return self._require_dict(
            result,
            "result",
            "Invalid mob/member_tool_declaration response",
        )

    async def apply_mob_member_tool_declaration(
        self,
        mob_id: str,
        agent_identity: str,
        request_id: str,
        expected_intent_revision: int,
        declaration: WireMemberToolDeclaration | dict[str, Any],
        convergence: WireIdentityConvergenceMode,
    ) -> dict[str, Any]:
        """Apply one revision-fenced durable member-tool declaration."""
        params = MobApplyMemberToolDeclarationParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            request_id=request_id,
            expected_intent_revision=expected_intent_revision,
            declaration=cast(WireMemberToolDeclaration, declaration),
            convergence=convergence,
        )
        result = await self._request(
            "mob/apply_member_tool_declaration",
            _wire_params(params),
        )
        return self._require_dict(
            result,
            "result",
            "Invalid mob/apply_member_tool_declaration response",
        )

    async def adopt_mob_member_identity_declaration(
        self,
        params: MobAdoptMemberIdentityDeclarationParams | dict[str, Any],
    ) -> dict[str, Any]:
        """Adopt one realized member under an explicit expected-absent declaration."""
        result = await self._request(
            "mob/adopt_member_identity_declaration",
            _wire_params(params),
        )
        return self._require_dict(
            result,
            "result",
            "Invalid mob/adopt_member_identity_declaration response",
        )

    async def resolve_mob_identity_convergence_block(
        self,
        mob_id: str,
        agent_identity: str,
        request_id: str,
        expected_desired_revision: int,
        observed_active_revision: int,
        convergence: WireIdentityConvergenceMode,
    ) -> dict[str, Any]:
        """Continue blocked identity convergence under exact revision fences."""
        params = MobResolveIdentityConvergenceBlockParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            request_id=request_id,
            expected_desired_revision=expected_desired_revision,
            observed_active_revision=observed_active_revision,
            convergence=convergence,
        )
        result = await self._request(
            "mob/resolve_identity_convergence_block",
            _wire_params(params),
        )
        return self._require_dict(
            result,
            "result",
            "Invalid mob/resolve_identity_convergence_block response",
        )

    async def mob_member_history(
        self,
        mob_id: str,
        agent_identity: str,
        *,
        from_index: int | None = None,
        limit: int | None = None,
    ) -> MobMemberHistoryResult:
        """Read one typed transcript page for a local or remote member."""
        params = MobMemberHistoryParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            from_index=from_index,
            limit=limit,
        )
        result = await self._request("mob/member_history", _wire_params(params))
        return self._parse_mob_member_history_result(result)

    async def mob_member_job(
        self, member_ref: MobMemberRef, job_id: str
    ) -> MobMemberJobResult:
        """Read one durable job of a mob member by member.

        ``member_ref`` is the opaque handle returned by spawn and member-list
        responses. A mob member's background shell jobs are recorded under
        its mob's realm tag, which :meth:`jobs_get` does not read; this call
        reads one such job, also after the member is retired. It answers
        only a job whose origin session the mob's own records hold for that
        member. Every other case (an unknown job, a job of another member or
        another mob, a member or a mob that does not exist, a caller the mob
        does not let read the member's history) raises the same
        ``MeerkatError`` that :meth:`jobs_get` raises for an unknown job id.
        The caller's principal must hold the mob's ``ReadHistory`` and
        ``SubscribeEvents`` scopes.
        The answer holds ``job``, as :meth:`jobs_get` answers it, and
        ``cancel_cause``: why the job's cancel was requested, where the
        request named a cause (``"origin_session_archived"`` where the
        archive of the session that started the job was the first to ask
        it to end, from that request on, before the job has ended as well
        as after), else ``None``. The
        vocabulary may grow; a word this SDK does not know is kept as it
        came.
        A server of an earlier release answers it as an unknown method.
        """
        params = MobMemberJobParams(member_ref=member_ref, job_id=job_id)
        return self._parse_mob_member_job_result(
            await self._request("mob/member_job", _wire_params(params)),
            "Invalid mob/member_job response",
        )

    async def mob_hosts(self, mob_id: str) -> list[MobHostStatus]:
        """List tracked member hosts with committed authority facts."""
        params = MobIdParams(mob_id=mob_id)
        result = await self._request("mob/hosts", _wire_params(params))
        context = "Invalid mob/hosts response"
        hosts = self._require_present_list_field(result, "hosts", context)
        return [
            self._parse_mob_host_status(row, f"{context}: hosts[{index}]")
            for index, row in enumerate(hosts)
        ]

    async def mob_route_installs(self, mob_id: str) -> MobRouteInstallsResult:
        """Read outstanding cross-host route-install obligations."""
        params = MobIdParams(mob_id=mob_id)
        result = await self._request("mob/route_installs", _wire_params(params))
        context = "Invalid mob/route_installs response"
        outstanding = self._require_present_list_field(
            result,
            "outstanding",
            context,
        )
        obligations = [
            self._parse_route_install_obligation(
                row,
                f"{context}: outstanding[{index}]",
            )
            for index, row in enumerate(outstanding)
        ]
        # Omitted on the wire when empty (and by servers that predate it).
        outstanding_external_raw = result.get("outstanding_external", [])
        if not isinstance(outstanding_external_raw, list):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: outstanding_external must be a list",
            )
        external_obligations = [
            self._parse_external_route_install_obligation(
                row,
                f"{context}: outstanding_external[{index}]",
            )
            for index, row in enumerate(outstanding_external_raw)
        ]
        return MobRouteInstallsResult(
            complete=self._require_bool_field(result, "complete", context),
            outstanding=obligations,
            outstanding_external=external_obligations,
        )

    async def bind_mob_host(
        self,
        mob_id: str,
        descriptor: WireHostBindingDescriptor | dict[str, Any],
    ) -> MobBindHostResult:
        """Bind a member-host daemon from its typed binding descriptor."""
        params = MobBindHostParams(
            mob_id=mob_id,
            descriptor=cast(WireHostBindingDescriptor, descriptor),
        )
        result = await self._request("mob/bind_host", _wire_params(params))
        context = "Invalid mob/bind_host response"
        return MobBindHostResult(
            authority_epoch=self._require_non_negative_integer_field(
                result,
                "authority_epoch",
                context,
            ),
            capabilities=self._parse_mob_host_capabilities(
                result.get("capabilities"),
                f"{context}: capabilities",
            ),
            host_id=self._require_string_field(result, "host_id", context),
        )

    async def revoke_mob_host(
        self,
        mob_id: str,
        host_id: str,
    ) -> MobRevokeHostResult:
        """Revoke a host and return the identities released from it."""
        params = MobRevokeHostParams(mob_id=mob_id, host_id=host_id)
        result = await self._request("mob/revoke_host", _wire_params(params))
        context = "Invalid mob/revoke_host response"
        return MobRevokeHostResult(
            host_id=self._require_string_field(result, "host_id", context),
            released_members=self._parse_nonempty_string_list(
                result.get("released_members"),
                f"{context}: released_members",
            ),
        )

    async def hard_cancel_mob_member(
        self,
        mob_id: str,
        agent_identity: str,
        reason: str,
    ) -> bool:
        """Hard-cancel a member using immediate user-interrupt authority."""
        params = MobHardCancelParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            reason=reason,
        )
        result = await self._request("mob/hard_cancel_member", _wire_params(params))
        return self._require_bool_field(
            result,
            "cancelled",
            "Invalid mob/hard_cancel_member response",
        )

    async def stop_mob_member_run(
        self,
        mob_id: str,
        agent_identity: str,
        run_id: str,
        reason: str,
    ) -> MobStopMemberRunResult:
        """Stop one exact run of a mob member (run-fenced Stop).

        A stale ``run_id`` returns a ``not_current`` receipt; it never
        interrupts a newer run or queued input.
        """
        params = MobStopMemberRunParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            run_id=run_id,
            reason=reason,
        )
        result = await self._request("mob/stop_member_run", _wire_params(params))
        context = "Invalid mob/stop_member_run response"
        return MobStopMemberRunResult(
            mob_id=self._require_string_field(result, "mob_id", context),
            agent_identity=self._require_string_field(result, "agent_identity", context),
            receipt=self._parse_run_stop_receipt(result.get("receipt"), context),
        )

    async def compact_mob_member(
        self,
        mob_id: str,
        agent_identity: str,
    ) -> MobCompactMemberResult:
        """Ask a live member's next compaction check to compact.

        The member is not respawned and its compaction thresholds do not
        change: the check before its next model request compacts. The outcome
        is ``requested``, or ``already_requested`` when a request no check
        consumed yet was already recorded. A dormant member is refused, never
        woken.
        """
        params = MobCompactMemberParams(mob_id=mob_id, agent_identity=agent_identity)
        result = await self._request("mob/compact_member", _wire_params(params))
        context = "Invalid mob/compact_member response"
        return MobCompactMemberResult(
            mob_id=self._require_string_field(result, "mob_id", context),
            agent_identity=self._require_string_field(result, "agent_identity", context),
            outcome=self._parse_compaction_request_outcome(result.get("outcome"), context),
        )

    async def open_mob_member_live(
        self,
        mob_id: str,
        agent_identity: str,
        *,
        turning_mode: RealtimeTurningMode | None = None,
        transport: MobMemberLiveTransport | None = None,
        execution_identity: dict[str, Any] | None = None,
    ) -> LiveOpenResult:
        """Open a member live channel while preserving its opaque bootstrap.

        The member's mob checks the member first, and the member's own live
        host serves the transport or refuses it typed. With
        ``transport="webrtc"`` the result is a WebRTC bootstrap: post the
        offer with :meth:`live_webrtc_answer` on this connection.

        ``execution_identity`` selects a channel-scoped execution profile, as
        on ``live/open``; for gpt-live-1 pass ``{"version": "v1",
        "profile_id": "openai.gpt-live-1.client-context.v1"}``. It requires
        ``transport="webrtc"``, a server composed with an execution-identity
        authority, and a member local to that server.
        """
        params = MobMemberLiveOpenParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            turning_mode=turning_mode,
            transport=transport,
            execution_identity=execution_identity,
        )
        result = await self._request("mob/member_live_open", _wire_params(params))
        return self._parse_live_open_result(
            result,
            "Invalid mob/member_live_open response",
        )

    async def close_mob_member_live(
        self,
        mob_id: str,
        agent_identity: str,
        channel_id: str,
    ) -> LiveCloseResult:
        """Close exactly the named member live channel."""
        params = MobMemberLiveChannelParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            channel_id=channel_id,
        )
        result = await self._request("mob/member_live_close", _wire_params(params))
        context = "Invalid mob/member_live_close response"
        status = self._require_string_field(result, "status", context)
        if status != "closed":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported status {status!r}",
            )
        return LiveCloseResult(status=cast("LiveCloseStatus", status))

    async def mob_member_live_status(
        self,
        mob_id: str,
        agent_identity: str,
        channel_id: str | None = None,
    ) -> LiveStatusResult:
        """Read a named channel or discover the member's active channel."""
        params = MobMemberLiveStatusParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            channel_id=channel_id,
        )
        result = await self._request("mob/member_live_status", _wire_params(params))
        return self._parse_live_status_result(
            result,
            "Invalid mob/member_live_status response",
        )

    async def control_mob_member_live(
        self,
        mob_id: str,
        agent_identity: str,
        channel_id: str,
        verb: BridgeLiveControlVerb,
    ) -> BridgeLiveControlOutcome:
        """Drive one typed turn-level control verb on a member channel."""
        requested_verb = verb.get("verb") if isinstance(verb, dict) else None
        if requested_verb not in {"commit_input", "interrupt", "truncate", "refresh"}:
            raise MeerkatError(
                "INVALID_ARGS",
                "mob/member_live_control verb must use the closed live-control vocabulary",
            )
        params = MobMemberLiveControlParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            channel_id=channel_id,
            verb=verb,
        )
        result = await self._request("mob/member_live_control", _wire_params(params))
        return self._parse_bridge_live_control_outcome(
            result,
            "Invalid mob/member_live_control response",
            requested_verb,
        )

    async def mob_turn_start(
        self,
        mob_id: str,
        agent_identity: str,
        prompt: WireContentInput,
        *,
        skill_refs: list[SkillRef] | None = None,
        turn_tool_overlay: PublicTurnToolOverlay | None = None,
        additional_instructions: list[str] | None = None,
        injected_context: list[WireContentInput] | None = None,
        transient_turn_context: str | None = None,
        keep_alive: bool | None = None,
        model: str | None = None,
        provider: str | None = None,
        self_hosted_server_id: str | None = None,
        max_tokens: int | None = None,
        system_prompt: str | None = None,
        output_schema: Any | None = None,
        structured_output_retries: int | None = None,
        provider_params: dict[str, Any] | None = None,
        reasoning_effort: ReasoningEffortLevel | dict[str, str] | None = None,
        auth_binding: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        """Start a turn on a mob member.

        ``injected_context`` carries host-attached ambient context delivered
        as separate typed transcript messages immediately before the turn's
        user message (excluded from semantic-memory indexing).

        ``self_hosted_server_id`` selects the exact configured local server
        for a self-hosted model instead of relying on model identity alone.

        ``provider_params`` and ``auth_binding`` carry the canonical
        Inherit/Set/Clear tri-state exactly as the wire does: pass
        ``{"action": "set", "value": ...}`` (or an untagged value, which the
        server admits as Set), ``{"action": "clear"}``, or omit the argument
        to inherit. The retired split ``clear_*`` keyword form is rejected by
        the server as an unknown field.

        ``reasoning_effort`` sets the member session's provider-neutral
        reasoning effort level for this turn and the turns after it (a level,
        for example ``"high"``), removes it (``{"action": "clear"}``), or
        keeps it (omitted). It is sent only to a server whose contract
        carries the option (``_REASONING_EFFORT_MIN_CONTRACT`` in this
        module).
        """
        self._require_reasoning_effort_support(reasoning_effort)
        params = MobTurnStartParams(
            mob_id=mob_id,
            agent_identity=agent_identity,
            prompt=prompt,
            skill_refs=_skill_refs_to_wire(skill_refs),
            turn_tool_overlay=turn_tool_overlay,
            additional_instructions=additional_instructions,
            injected_context=injected_context,
            transient_turn_context=transient_turn_context,
            keep_alive=keep_alive,
            model=model,
            provider=provider,
            self_hosted_server_id=self_hosted_server_id,
            max_tokens=max_tokens,
            system_prompt=system_prompt,
            output_schema=output_schema,
            structured_output_retries=structured_output_retries,
            provider_params=provider_params,
            auth_binding=auth_binding,
        )
        wire = _wire_value(params)
        if reasoning_effort is not None:
            wire["reasoning_effort"] = reasoning_effort
        self._opt_out_of_turn_session_events(wire)
        return await self._request("mob/turn_start", wire)

    async def mob_member_inbox(
        self,
        mob_id: str,
        agent_identity: str,
        *,
        ended_tail: int | None = None,
    ) -> MobMemberInboxResult:
        """Read what a mob member was sent (``mob/member_inbox``).

        See :meth:`meerkat.Mob.member_inbox`.
        """
        params: dict[str, Any] = {"mob_id": mob_id, "agent_identity": agent_identity}
        if ended_tail is not None:
            params["ended_tail"] = ended_tail
        result = await self._request("mob/member_inbox", params)
        return parse_member_inbox(result, "Invalid mob/member_inbox response")

    async def mob_member_status(
        self, mob_id: str, agent_identity: str
    ) -> MobMemberSnapshot:
        params = MobMemberParams(mob_id=mob_id, agent_identity=agent_identity)
        result = await self._request("mob/member_status", _wire_value(params))
        resolved_capabilities = self._parse_resolved_model_capabilities(
            result.get("resolved_capabilities")
        )
        peer_connectivity = self._parse_mob_peer_connectivity(
            result.get("peer_connectivity"),
            "Invalid mob/member_status response",
        )
        kickoff = self._optional_dict_field(
            result,
            "kickoff",
            "Invalid mob/member_status response",
        )
        preview_unavailable = self._parse_member_preview_unavailable(
            result, "Invalid mob/member_status response"
        )
        registration_refusal = self._parse_member_registration_refusal(
            result, "Invalid mob/member_status response"
        )
        custody_deferred = self._parse_member_custody_deferral(
            result, "Invalid mob/member_status response"
        )
        return {
            "status": self._require_string_field(
                result,
                "status",
                "Invalid mob/member_status response",
            ),
            # The opaque member handle is runtime-owned: read it from the
            # payload rather than synthesizing it client-side from
            # {mob_id, agent_identity}.
            "member_ref": self._require_string_field(
                result,
                "member_ref",
                "Invalid mob/member_status response",
            ),
            **(
                {"output_preview": str(result["output_preview"])}
                if result.get("output_preview") is not None
                else {}
            ),
            **(
                {"error": str(result["error"])}
                if result.get("error") is not None
                else {}
            ),
            "tokens_used": self._require_non_negative_integer_field(
                result,
                "tokens_used",
                "Invalid mob/member_status response",
            ),
            "is_final": self._require_bool_field(
                result,
                "is_final",
                "Invalid mob/member_status response",
            ),
            **(
                {"resolved_capabilities": resolved_capabilities}
                if resolved_capabilities is not None
                else {}
            ),
            **(
                {"peer_connectivity": peer_connectivity}
                if peer_connectivity is not None
                else {}
            ),
            **({"kickoff": kickoff} if kickoff is not None else {}),
            **(
                {"external_member": result["external_member"]}
                if "external_member" in result
                else {}
            ),
            **(
                {
                    "progress": self._parse_member_progress_snapshot(
                        result["progress"],
                        "Invalid mob/member_status response",
                    )
                }
                if result.get("progress") is not None
                else {}
            ),
            # Preserve `current_session_id` as diagnostic status/continuity data only.
            **(
                {"current_session_id": str(result["current_session_id"])}
                if isinstance(result.get("current_session_id"), str)
                else {}
            ),
            **(
                {"preview_unavailable": preview_unavailable}
                if preview_unavailable is not None
                else {}
            ),
            **(
                {"registration_refusal": registration_refusal}
                if registration_refusal is not None
                else {}
            ),
            **(
                {"custody_deferred": custody_deferred}
                if custody_deferred is not None
                else {}
            ),
        }

    async def wait_mob_kickoff(
        self,
        mob_id: str,
        *,
        member_ids: list[str] | None = None,
        timeout_ms: int | None = None,
    ) -> list[MobKickoffMemberSnapshot]:
        params: dict[str, Any] = {"mob_id": mob_id}
        if member_ids is not None:
            params["member_ids"] = member_ids
        if timeout_ms is not None:
            params["timeout_ms"] = timeout_ms
        result = await self._request("mob/wait_kickoff", params)
        members = self._require_list_field(
            result, "members", "Invalid mob/wait_kickoff response"
        )
        normalized: list[MobKickoffMemberSnapshot] = []
        for entry in members:
            if not isinstance(entry, dict):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/wait_kickoff response: member entry must be an object",
                )
            peer_connectivity = self._parse_mob_peer_connectivity(
                entry.get("peer_connectivity"),
                "Invalid mob/wait_kickoff response",
            )
            kickoff = self._optional_dict_field(
                entry,
                "kickoff",
                "Invalid mob/wait_kickoff response",
            )
            preview_unavailable = self._parse_member_preview_unavailable(
                entry, "Invalid mob/wait_kickoff response"
            )
            registration_refusal = self._parse_member_registration_refusal(
                entry, "Invalid mob/wait_kickoff response"
            )
            custody_deferred = self._parse_member_custody_deferral(
                entry, "Invalid mob/wait_kickoff response"
            )
            normalized.append(
                {
                    "agent_identity": self._require_string_field(
                        entry,
                        "agent_identity",
                        "Invalid mob/wait_kickoff response",
                    ),
                    "status": self._require_string_field(
                        entry,
                        "status",
                        "Invalid mob/wait_kickoff response",
                    ),
                    **(
                        {"output_preview": str(entry["output_preview"])}
                        if entry.get("output_preview") is not None
                        else {}
                    ),
                    **(
                        {"error": str(entry["error"])}
                        if entry.get("error") is not None
                        else {}
                    ),
                    "tokens_used": self._require_non_negative_integer_field(
                        entry,
                        "tokens_used",
                        "Invalid mob/wait_kickoff response",
                    ),
                    "is_final": self._require_bool_field(
                        entry,
                        "is_final",
                        "Invalid mob/wait_kickoff response",
                    ),
                    **(
                        {"peer_connectivity": peer_connectivity}
                        if peer_connectivity is not None
                        else {}
                    ),
                    **({"kickoff": kickoff} if kickoff is not None else {}),
                    **(
                        {"preview_unavailable": preview_unavailable}
                        if preview_unavailable is not None
                        else {}
                    ),
                    **(
                        {"registration_refusal": registration_refusal}
                        if registration_refusal is not None
                        else {}
                    ),
                    **(
                        {"custody_deferred": custody_deferred}
                        if custody_deferred is not None
                        else {}
                    ),
                }
            )
        return normalized

    async def wait_mob_ready(
        self,
        mob_id: str,
        *,
        member_ids: list[str] | None = None,
        timeout_ms: int | None = None,
    ) -> list[MobReadyMemberSnapshot]:
        params: dict[str, Any] = {"mob_id": mob_id}
        if member_ids is not None:
            params["member_ids"] = member_ids
        if timeout_ms is not None:
            params["timeout_ms"] = timeout_ms
        result = await self._request("mob/wait_ready", params)
        members = self._require_list_field(
            result, "members", "Invalid mob/wait_ready response"
        )
        normalized: list[MobReadyMemberSnapshot] = []
        for entry in members:
            if not isinstance(entry, dict):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid mob/wait_ready response: member entry must be an object",
                )
            peer_connectivity = self._parse_mob_peer_connectivity(
                entry.get("peer_connectivity"),
                "Invalid mob/wait_ready response",
            )
            kickoff = self._optional_dict_field(
                entry,
                "kickoff",
                "Invalid mob/wait_ready response",
            )
            preview_unavailable = self._parse_member_preview_unavailable(
                entry, "Invalid mob/wait_ready response"
            )
            registration_refusal = self._parse_member_registration_refusal(
                entry, "Invalid mob/wait_ready response"
            )
            custody_deferred = self._parse_member_custody_deferral(
                entry, "Invalid mob/wait_ready response"
            )
            normalized.append(
                {
                    "agent_identity": self._require_string_field(
                        entry,
                        "agent_identity",
                        "Invalid mob/wait_ready response",
                    ),
                    "status": self._require_string_field(
                        entry,
                        "status",
                        "Invalid mob/wait_ready response",
                    ),
                    **(
                        {"output_preview": str(entry["output_preview"])}
                        if entry.get("output_preview") is not None
                        else {}
                    ),
                    **(
                        {"error": str(entry["error"])}
                        if entry.get("error") is not None
                        else {}
                    ),
                    "tokens_used": self._require_non_negative_integer_field(
                        entry,
                        "tokens_used",
                        "Invalid mob/wait_ready response",
                    ),
                    "is_final": self._require_bool_field(
                        entry,
                        "is_final",
                        "Invalid mob/wait_ready response",
                    ),
                    **(
                        {"peer_connectivity": peer_connectivity}
                        if peer_connectivity is not None
                        else {}
                    ),
                    **({"kickoff": kickoff} if kickoff is not None else {}),
                    **(
                        {"preview_unavailable": preview_unavailable}
                        if preview_unavailable is not None
                        else {}
                    ),
                    **(
                        {"registration_refusal": registration_refusal}
                        if registration_refusal is not None
                        else {}
                    ),
                    **(
                        {"custody_deferred": custody_deferred}
                        if custody_deferred is not None
                        else {}
                    ),
                }
            )
        return normalized

    async def spawn_mob_helper(
        self,
        mob_id: str,
        prompt: str,
        *,
        result_label: str,
        max_text_bytes: int,
        agent_identity: str | None = None,
        role_name: str | None = None,
        model_override: str | None = None,
        auth_binding: WireAuthBindingRef | dict[str, str] | None = None,
        runtime_mode: str | None = None,
        backend: str | None = None,
    ) -> MobHelperResult:
        result = await self._request(
            "mob/spawn_helper",
            {
                "mob_id": mob_id,
                "prompt": prompt,
                "result_label": result_label,
                "max_text_bytes": max_text_bytes,
                "agent_identity": agent_identity,
                "role_name": role_name,
                "model_override": model_override,
                "auth_binding": _wire_value(auth_binding),
                "runtime_mode": runtime_mode,
                "backend": backend,
            },
        )
        return self._parse_mob_helper_result(
            result,
            "Invalid mob/spawn_helper response",
        )

    async def fork_mob_helper(
        self,
        mob_id: str,
        source_member_id: str,
        prompt: str,
        *,
        result_label: str,
        max_text_bytes: int,
        agent_identity: str | None = None,
        role_name: str | None = None,
        model_override: str | None = None,
        auth_binding: WireAuthBindingRef | dict[str, str] | None = None,
        fork_context: dict[str, Any] | None = None,
        runtime_mode: str | None = None,
        backend: str | None = None,
    ) -> MobHelperResult:
        result = await self._request(
            "mob/fork_helper",
            {
                "mob_id": mob_id,
                "source_member_id": source_member_id,
                "prompt": prompt,
                "result_label": result_label,
                "max_text_bytes": max_text_bytes,
                "agent_identity": agent_identity,
                "role_name": role_name,
                "model_override": model_override,
                "auth_binding": _wire_value(auth_binding),
                "fork_context": fork_context,
                "runtime_mode": runtime_mode,
                "backend": backend,
            },
        )
        return self._parse_mob_helper_result(
            result,
            "Invalid mob/fork_helper response",
        )

    async def fork_mob_member(
        self,
        mob_id: str,
        source_member_id: str,
        agent_identity: str,
        *,
        message_index: int | None = None,
        profile: str | None = None,
        runtime_mode: WireMobRuntimeMode | None = None,
    ) -> MobForkMemberResult:
        """Fork a member's session at a message boundary into a new member.

        The new member ``agent_identity`` holds the source's messages before
        ``message_index`` (its committed end when ``None``) and takes the
        source member's profile and runtime mode unless named. A source
        whose turn is in flight is refused with ``SESSION_BUSY``, and
        nothing is seated.
        """
        params: dict[str, Any] = {
            "mob_id": mob_id,
            "source_member_id": source_member_id,
            "agent_identity": agent_identity,
        }
        for key, value in {
            "message_index": message_index,
            "profile": profile,
            "runtime_mode": runtime_mode,
        }.items():
            if value is not None:
                params[key] = value
        result: MobForkMemberResult | dict[str, Any] = await self._request(
            "mob/fork_member", params
        )
        if isinstance(result, MobForkMemberResult):
            return result
        context = "Invalid mob/fork_member response"
        message_count = self._require_number_field(result, "message_count", context)
        if not isinstance(message_count, int) or message_count < 0:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: message_count must be a non-negative integer",
            )
        return MobForkMemberResult(
            agent_identity=self._require_string_field(result, "agent_identity", context),
            member_ref=self._require_string_field(result, "member_ref", context),
            session_id=self._require_string_field(result, "session_id", context),
            source_session_id=self._require_string_field(
                result, "source_session_id", context
            ),
            message_count=message_count,
        )

    async def create_mob_profile(
        self, name: str, profile: MobProfile
    ) -> StoredMobProfile:
        return await self._request(
            "mob/profile/create", {"name": name, "profile": profile}
        )

    async def get_mob_profile(self, name: str) -> StoredMobProfile | None:
        raw = await self._request("mob/profile/get", {"name": name})
        if raw.get("not_found") is True:
            return None
        return raw

    async def list_mob_profiles(self) -> list[StoredMobProfile]:
        raw = await self._request("mob/profile/list", {})
        profiles = self._require_present_list_field(
            raw, "profiles", "Invalid mob/profile/list response"
        )
        parsed: list[StoredMobProfile] = []
        for idx, profile in enumerate(profiles):
            entry = self._require_dict(
                profile,
                f"profiles[{idx}]",
                "Invalid mob/profile/list response",
            )
            self._require_string_field(
                entry, "name", "Invalid mob/profile/list response"
            )
            parsed.append(entry)  # type: ignore[arg-type]
        return parsed

    async def update_mob_profile(
        self,
        name: str,
        profile: MobProfile,
        expected_revision: int,
    ) -> StoredMobProfile:
        return await self._request(
            "mob/profile/update",
            {
                "name": name,
                "profile": profile,
                "expected_revision": expected_revision,
            },
        )

    async def delete_mob_profile(
        self,
        name: str,
        expected_revision: int,
    ) -> DeletedMobProfile:
        return await self._request(
            "mob/profile/delete",
            {"name": name, "expected_revision": expected_revision},
        )

    async def wire_mob_members(
        self, mob_id: str, member: str, peer: str | dict[str, Any]
    ) -> None:
        payload = MobWireParams(
            mob_id=mob_id,
            member=member,
            peer={"local": peer} if isinstance(peer, str) else peer,
        )
        await self._request("mob/wire", _wire_params(payload))

    async def mob_wire_members_batch(
        self,
        mob_id: str,
        edges: list[MobWireMembersBatchEdgeInput],
    ) -> MobWireMembersBatchResult:
        payload = {
            "mob_id": mob_id,
            "edges": [_normalize_mob_wire_members_batch_edge(edge) for edge in edges],
        }
        result = await self._request("mob/wire_members_batch", payload)
        return _parse_mob_wire_members_batch_report(result)

    async def unwire_mob_members(
        self, mob_id: str, member: str, peer: str | dict[str, Any]
    ) -> None:
        payload = MobUnwireParams(
            mob_id=mob_id,
            member=member,
            peer={"local": peer} if isinstance(peer, str) else peer,
        )
        await self._request("mob/unwire", _wire_params(payload))

    async def mob_lifecycle(self, mob_id: str, action: MobLifecycleAction) -> None:
        """Drive a mob through a typed lifecycle transition.

        ``action`` must be one of the `MobLifecycleAction` literals
        ("stop", "resume", "complete", "reset", "destroy"). The wire
        contract rejects any other value.
        """
        await self._request("mob/lifecycle", {"mob_id": mob_id, "action": action})

    async def mob_snapshot(self, mob_id: str) -> dict[str, Any]:
        """Point-in-time aggregate of mob status plus member list.

        Wraps the ``mob/snapshot`` RPC. Returns
        ``{mob_id, status, members}`` in one atomic call so consumers
        do not have to compose ``mob/status`` + ``mob/members`` or fall
        back to event-stream projection for point-in-time state.
        """
        return await self._request("mob/snapshot", {"mob_id": mob_id})

    async def mob_destroy(self, mob_id: str) -> dict[str, Any]:
        """Destroy a mob and surface the structured ``MobDestroyReport``.

        Wraps the ``mob/destroy`` RPC. Unlike
        ``mob/lifecycle`` with ``action="destroy"``, this dedicated
        endpoint has a predictable response shape
        (``{mob_id, ok, destroy_report}``) that does not require
        branching on an action string.
        """
        return await self._request("mob/destroy", {"mob_id": mob_id})

    async def mob_rotate_supervisor(self, mob_id: str) -> MobRotateSupervisorResult:
        """Rotate the supervisor bridge for all members of a mob.

        Wraps the ``mob/rotate_supervisor`` RPC. Returns
        the full ``SupervisorRotationReport`` so operators can inspect
        per-member rotation outcomes instead of getting a bare
        ``ok: true``.
        """
        return await self._request("mob/rotate_supervisor", {"mob_id": mob_id})

    async def mob_claim_callback_route(
        self, mob_id: str, claim_token: str
    ) -> MobClaimCallbackRouteResult:
        """Claim a mob's member callback route for this connection.

        Wraps the ``mob/claim_callback_route`` RPC. A mob restored after a
        restart, or one whose owning connection closed, has no callback
        route: its members' callback tools fail ``tool_unavailable`` until a
        connection claims it with the mob's claim token, the one
        ``create_mob`` returned to its creator (``Mob.claim_token``); a lost
        token cannot be minted again, so a creator that must claim after a
        restart persists it (destroying and creating the mob again is the
        only recovery). After the claim, its live and future members call
        the tools this connection registered. A claim is refused with ``-32002``, its reason
        in ``data.reason``: ``claim_token_mismatch`` for another token,
        ``not_claimable`` for a mob created without one, and
        ``held_by_open_connection`` while the connection that holds the
        route is still open.
        """
        return await self._request(
            "mob/claim_callback_route",
            {"mob_id": mob_id, "claim_token": claim_token},
        )

    async def mob_submit_work(
        self,
        member_ref: MobMemberRef,
        content: Any,
        *,
        work_ref: str | None = None,
        origin: WorkOrigin = "external",
        injected_context: list[WireContentInput] | None = None,
        transient_turn_context: str | None = None,
        objective_id: str | None = None,
    ) -> dict[str, Any]:
        """Submit a unit of work to a mob member through the work lane.

        ``member_ref`` is the opaque handle returned by
        ``ensure_member``/``spawn_helper``/``fork_helper`` and member-list
        responses. The server resolves it to the current incarnation, so
        callers never pass raw ``generation`` / ``fence_token`` values.
        ``origin`` is ``"external"`` for user-originated turns and
        ``"internal"`` for mob-orchestration work. When ``work_ref`` is
        omitted the server generates a fresh UUID. ``injected_context``
        carries host-attached ambient context delivered as separate typed
        transcript messages immediately before the work content (queue-mode
        turn-driven delivery only; steer and autonomous-inbox dispatch reject
        it fail-closed).
        """
        params: dict[str, Any] = {
            "member_ref": member_ref,
            "content": content,
            "origin": origin,
        }
        if work_ref is not None:
            params["work_ref"] = work_ref
        if injected_context:
            params["injected_context"] = injected_context
        if transient_turn_context is not None:
            params["transient_turn_context"] = transient_turn_context
        if objective_id is not None:
            params["objective_id"] = objective_id
        return await self._request("mob/submit_work", params)

    async def mob_conclude_objective(
        self, member_ref: MobMemberRef, objective_id: str, outcome: str
    ) -> MobConcludeObjectiveResult:
        """Conclude a machine-owned kickoff objective."""
        params = MobConcludeObjectiveParams(
            member_ref=member_ref, objective_id=objective_id, outcome=outcome
        )
        result = await self._request("mob/conclude_objective", params.__dict__)
        context = "Invalid mob/conclude_objective response"
        return MobConcludeObjectiveResult(
            member_ref=self._require_string_field(result, "member_ref", context),
            objective_id=self._require_string_field(result, "objective_id", context),
            concluded=self._require_bool_field(result, "concluded", context),
        )

    async def mob_cancel_work(self, mob_id: str, work_ref: str) -> dict[str, Any]:
        """Always refused: the server does not cancel one unit of work.

        Wraps the ``mob/cancel_work`` RPC. The server refuses every call and
        cancels nothing; the submitted unit runs on. The refusal is raised as
        ``MeerkatError``, with ``code`` ``"-32602"`` for an otherwise valid
        call. To cancel all of a member's work, use
        :meth:`mob_cancel_all_work`.
        """
        result = await self._request(
            "mob/cancel_work", {"mob_id": mob_id, "work_ref": work_ref}
        )
        context = "Invalid mob/cancel_work response"
        return {
            "mob_id": self._require_string_field(result, "mob_id", context),
            "ok": self._require_bool_field(result, "ok", context),
        }

    async def mob_cancel_all_work(self, member_ref: MobMemberRef) -> dict[str, Any]:
        """Cancel all in-flight work for a specific mob member.

        ``member_ref`` is the opaque handle returned by
        ``ensure_member``/``spawn_helper``/``fork_helper`` and member-list
        responses.
        """
        result = await self._request(
            "mob/cancel_all_work",
            {"member_ref": member_ref},
        )
        context = "Invalid mob/cancel_all_work response"
        return {
            "mob_id": self._require_string_field(result, "mob_id", context),
            "ok": self._require_bool_field(result, "ok", context),
        }

    async def append_mob_system_context(
        self,
        mob_id: str,
        agent_identity: str,
        text: str,
        *,
        source: str | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any]:
        result = await self._request(
            "mob/append_system_context",
            {
                "mob_id": mob_id,
                "agent_identity": agent_identity,
                "text": text,
                "source": source,
                "idempotency_key": idempotency_key,
            },
        )
        resolved_identity = result.get("agent_identity")
        if not isinstance(resolved_identity, str) or not resolved_identity:
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid mob/append_system_context response: missing agent_identity",
            )
        return {
            "mob_id": str(result.get("mob_id", mob_id)),
            "agent_identity": resolved_identity,
            "status": self._parse_wire_append_system_context_status(
                result.get("status"),
                "Invalid mob/append_system_context response: invalid status",
            ),
        }

    async def list_mob_flows(self, mob_id: str) -> list[str]:
        result = await self._request("mob/flows", {"mob_id": mob_id})
        context = "Invalid mob/flows response"
        self._require_string_field(result, "mob_id", context)
        flows = self._require_present_list_field(result, "flows", context)
        for idx, flow in enumerate(flows):
            if not isinstance(flow, str) or not flow:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: flows[{idx}] must be string",
                )
        return flows

    async def run_mob_flow(
        self, mob_id: str, flow_id: str, params: dict[str, Any] | None = None
    ) -> str:
        result = await self._request(
            "mob/flow_run",
            {"mob_id": mob_id, "flow_id": flow_id, "params": params or {}},
        )
        return self._require_string_field(
            result, "run_id", "Invalid mob/flow_run response"
        )

    async def run_mob(
        self,
        mob_id: str,
        params: dict[str, Any] | None = None,
        *,
        prompt: str | None = None,
        flow_id: str | None = None,
    ) -> str:
        payload = MobRunParams(
            mob_id=mob_id,
            params=params or {},
            prompt=prompt,
            flow_id=flow_id,
        )
        result: MobFlowRunResult | dict[str, Any] = await self._request(
            "mob/run",
            _wire_params(payload),
        )
        if isinstance(result, dict):
            return self._require_string_field(
                result, "run_id", "Invalid mob/run response"
            )
        return result.run_id

    async def get_mob_flow_status(
        self, mob_id: str, run_id: str
    ) -> dict[str, Any] | None:
        result = await self._request(
            "mob/flow_status", {"mob_id": mob_id, "run_id": run_id}
        )
        run = result.get("run")
        if not isinstance(run, dict):
            return None
        execution_binding = result.get("execution_binding")
        if execution_binding is None:
            return run
        return {**run, "execution_binding": execution_binding}

    async def get_mob_run_result(
        self, mob_id: str, run_id: str
    ) -> dict[str, Any] | None:
        params = MobRunResultParams(mob_id=mob_id, run_id=run_id)
        result: MobRunResult | dict[str, Any] = await self._request(
            "mob/run_result", _wire_params(params)
        )
        if isinstance(result, dict):
            return result.get("run")
        return result.run

    async def cancel_mob_flow(self, mob_id: str, run_id: str) -> None:
        await self._request("mob/flow_cancel", {"mob_id": mob_id, "run_id": run_id})

    async def subscribe_mob_events(self, mob_id: str) -> EventSubscription:
        return await self._open_event_subscription(
            "mob/stream_open",
            {"mob_id": mob_id},
            "mob/stream_close",
            self._parse_attributed_mob_event,
        )

    async def subscribe_mob_member_events(
        self,
        mob_id: str,
        agent_identity: str,
        *,
        cursor: MobStreamCursor | None = None,
    ) -> EventSubscription:
        """Subscribe to one mob member's events.

        Without ``cursor`` the stream is live. With the ``epoch`` and ``seq``
        of the last event received (``subscription.last_event_epoch`` and
        ``subscription.last_event_seq``), it first replays the events the
        member still retains after that position; a cursor of another
        sequence space replays the current space from its earliest retained
        event.
        """
        params: dict[str, Any] = {"mob_id": mob_id, "agent_identity": agent_identity}
        if cursor is not None:
            params["cursor"] = _wire_params(cursor)
        return await self._open_event_subscription(
            "mob/stream_open",
            params,
            "mob/stream_close",
            self._parse_agent_event_envelope,
        )

    async def _open_event_subscription(
        self,
        open_method: str,
        params: dict[str, Any],
        close_method: str,
        parser: Any,
    ) -> EventSubscription:
        if not self._dispatcher:
            raise MeerkatError("NOT_CONNECTED", "Client not connected")
        if open_method == "mob/stream_open" and "agent_identity" in params:
            result = await self._request(open_method, params)
        else:
            result = await self._request(open_method, params)
        stream_id = str(result.get("stream_id", ""))
        if not stream_id:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{open_method} did not return stream_id"
            )
        queue = self._dispatcher.subscribe_stream(stream_id)

        async def _close_remote(active_stream_id: str) -> None:
            # Await stream-close authority before tearing down local dispatch:
            # a rejected close must leave the subscription delivering events.
            await self._request(close_method, {"stream_id": active_stream_id})
            self._dispatcher.unsubscribe_stream(active_stream_id)

        return EventSubscription(
            stream_id=stream_id,
            event_queue=queue,
            dispatcher=self._dispatcher,
            close_remote=_close_remote,
            parse_event_fn=parser,
        )

    @staticmethod
    def _parse_agent_event_envelope(raw: dict[str, Any]) -> EventEnvelope:
        return parse_agent_event_envelope(raw)

    @staticmethod
    def _parse_attributed_mob_event(raw: dict[str, Any]) -> AttributedEvent:
        context = "Invalid attributed mob event"
        # The runtime wire shape (meerkat-mob AttributedEvent) carries a typed
        # source ``{identity, generation}`` record (AgentRuntimeId) and a
        # ``role`` (ProfileName) string — NOT a free-form ``source`` string.
        # Mirror the TypeScript/web parsers: validate the source record
        # (require non-empty ``identity`` + non-negative integer
        # ``generation``) and the ``role`` field, raising on
        # absence/malformation. The public ``AttributedEvent`` dataclass
        # exposes ``source: str``, so the validated ``identity`` is projected
        # into it. Nothing is coalesced to "" — malformed frames fail closed.
        source = MeerkatClient._require_dict(raw.get("source"), "source", context)
        identity = MeerkatClient._require_string_field(source, "identity", context)
        generation = MeerkatClient._require_number_field(source, "generation", context)
        if not isinstance(generation, int) or generation < 0:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: source generation must be a non-negative integer",
            )
        return AttributedEvent(
            source=identity,
            role=MeerkatClient._require_string_field(raw, "role", context),
            envelope=MeerkatClient._parse_agent_event_envelope(
                MeerkatClient._require_dict(raw.get("envelope"), "envelope", context)
            ),
            source_fence_token=MeerkatClient._optional_number_field(
                raw, "source_fence_token", context
            ),
        )

    # -- Internal methods used by Session ----------------------------------

    async def _start_turn(
        self,
        session_id: str,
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
        self._require_reasoning_effort_support(reasoning_effort)
        params: StartTurnParams = {"session_id": session_id, "prompt": prompt}
        if injected_context is not None:
            params["injected_context"] = injected_context
        if transient_turn_context is not None:
            params["transient_turn_context"] = transient_turn_context
        wire_refs = _skill_refs_to_wire(skill_refs)
        if wire_refs is not None:
            params["skill_refs"] = wire_refs
        if turn_tool_overlay is not None:
            params["turn_tool_overlay"] = _wire_value(turn_tool_overlay)
        if additional_instructions is not None:
            params["additional_instructions"] = additional_instructions
        if keep_alive is not None:
            params["keep_alive"] = keep_alive
        if model is not None:
            params["model"] = model
        if provider is not None:
            params["provider"] = provider
        if self_hosted_server_id is not None:
            params["self_hosted_server_id"] = self_hosted_server_id
        if system_prompt is not None:
            params["system_prompt"] = system_prompt
        _forward_turn_build_settings(params, max_tokens, output_schema, structured_output_retries)
        if provider_params is not None:
            params["provider_params"] = provider_params
        if reasoning_effort is not None:
            params["reasoning_effort"] = reasoning_effort
        if auth_binding is not None:
            params["auth_binding"] = _wire_value(auth_binding)
        self._opt_out_of_turn_session_events(params)
        raw = await self._request("turn/start", params)
        return self._parse_run_result(raw)

    def _start_turn_streaming(
        self,
        session_id: str,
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
        _session: Session | None = None,
    ) -> EventStream:
        if not self._dispatcher or not self._process or not self._process.stdin:
            raise MeerkatError("NOT_CONNECTED", "Client not connected")
        self._require_reasoning_effort_support(reasoning_effort)
        self._request_id += 1
        request_id = self._request_id
        event_queue = self._dispatcher.subscribe_events(session_id)
        response_future = self._dispatcher.expect_response(request_id)
        params: StartTurnParams = {"session_id": session_id, "prompt": prompt}
        if injected_context is not None:
            params["injected_context"] = injected_context
        if transient_turn_context is not None:
            params["transient_turn_context"] = transient_turn_context
        wire_refs = _skill_refs_to_wire(skill_refs)
        if wire_refs is not None:
            params["skill_refs"] = wire_refs
        if turn_tool_overlay is not None:
            params["turn_tool_overlay"] = _wire_value(turn_tool_overlay)
        if additional_instructions is not None:
            params["additional_instructions"] = additional_instructions
        if keep_alive is not None:
            params["keep_alive"] = keep_alive
        if model is not None:
            params["model"] = model
        if provider is not None:
            params["provider"] = provider
        if self_hosted_server_id is not None:
            params["self_hosted_server_id"] = self_hosted_server_id
        if system_prompt is not None:
            params["system_prompt"] = system_prompt
        _forward_turn_build_settings(params, max_tokens, output_schema, structured_output_retries)
        if provider_params is not None:
            params["provider_params"] = provider_params
        if reasoning_effort is not None:
            params["reasoning_effort"] = reasoning_effort
        if auth_binding is not None:
            params["auth_binding"] = _wire_value(auth_binding)
        request = {
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "turn/start",
            "params": params,
        }
        data = (json.dumps(request) + "\n").encode()
        return EventStream(
            session_id=session_id,
            event_queue=event_queue,
            response_future=response_future,
            dispatcher=self._dispatcher,
            parse_result=self._parse_run_result,
            pending_send=(self._process.stdin, data),
            session=_session,
        )

    async def _interrupt(self, session_id: str) -> InterruptResult:
        return await self._request("turn/interrupt", {"session_id": session_id})

    async def _stop_run(
        self, session_id: str, run_id: str, reason: str
    ) -> StopRunResult:
        params = StopRunParams(session_id=session_id, run_id=run_id, reason=reason)
        result = await self._request("turn/stop_run", _wire_params(params))
        context = "Invalid turn/stop_run response"
        return StopRunResult(
            session_id=self._require_string_field(result, "session_id", context),
            receipt=self._parse_run_stop_receipt(result.get("receipt"), context),
        )

    async def _compact(self, session_id: str) -> CompactSessionResult:
        params = CompactSessionParams(session_id=session_id)
        result = await self._request("session/compact", _wire_params(params))
        context = "Invalid session/compact response"
        return CompactSessionResult(
            session_id=self._require_string_field(result, "session_id", context),
            outcome=self._parse_compaction_request_outcome(result.get("outcome"), context),
        )

    @staticmethod
    def _parse_compaction_request_outcome(
        raw: Any, context: str
    ) -> WireCompactionRequestOutcome:
        """Validate a compaction request's outcome (a closed vocabulary)."""
        if raw not in ("requested", "already_requested"):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: outcome must be 'requested' or 'already_requested'",
            )
        return raw

    async def _recall_input(
        self,
        session_id: str,
        *,
        input_id: str | None = None,
        idempotency_key: str | None = None,
    ) -> RecallInputResult:
        if (input_id is None) == (idempotency_key is None):
            raise ValueError(
                "exactly one of input_id or idempotency_key must be provided"
            )
        selector = (
            {"by": "input_id", "value": input_id}
            if input_id is not None
            else {"by": "idempotency_key", "value": idempotency_key}
        )
        result = await self._request(
            "session/recall_input", {"session_id": session_id, "selector": selector}
        )
        context = "Invalid session/recall_input response"
        return RecallInputResult(
            session_id=self._require_string_field(result, "session_id", context),
            recall=self._parse_queued_input_recall(result.get("recall"), context),
        )

    @staticmethod
    def _parse_queued_input_recall(raw: Any, context: str) -> WireQueuedInputRecall:
        """Validate the recall answer's discriminator and required fields.

        The answer is a tagged union on ``outcome``: ``abandoned`` carries the
        attempt count, ``not_queued`` the input's phase (and the run that
        holds it), and ``already_terminal`` the terminal class.
        """
        if not isinstance(raw, dict):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: recall must be an object")
        if not isinstance(raw.get("input_id"), str):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: recall.input_id must be a string"
            )
        outcome = raw.get("outcome")
        if outcome == "abandoned":
            attempts = raw.get("attempt_count", 0)
            if isinstance(attempts, bool) or not isinstance(attempts, int) or attempts < 0:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: attempt_count must be a non-negative integer",
                )
            raw.setdefault("attempt_count", 0)
        elif outcome == "not_queued":
            if not isinstance(raw.get("phase"), str):
                raise MeerkatError(
                    "INVALID_RESPONSE", f"{context}: a not_queued recall needs a phase"
                )
            run_id = raw.get("run_id")
            if run_id is not None and not isinstance(run_id, str):
                raise MeerkatError(
                    "INVALID_RESPONSE", f"{context}: run_id must be a string"
                )
        elif outcome == "already_terminal":
            if not isinstance(raw.get("terminal"), str):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: an already_terminal recall needs a terminal",
                )
        elif not isinstance(outcome, str) or not outcome:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: recall.outcome must be a string"
            )
        # An outcome this SDK does not know is kept as it is: the list of
        # outcomes can grow, and the caller reads the string it got.
        return cast(WireQueuedInputRecall, raw)

    @staticmethod
    def _parse_run_stop_receipt(raw: Any, context: str) -> WireRunStopReceipt:
        """Validate the run-stop receipt discriminator and required fields.

        The receipt is a tagged union on ``outcome``: ``stopped`` carries the
        contributors, ``not_current`` the current run (if any), and
        ``not_stoppable`` the runtime state that refused the stop.
        """
        if not isinstance(raw, dict):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: receipt must be an object")
        outcome = raw.get("outcome")
        if not isinstance(raw.get("run_id"), str):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: receipt.run_id must be a string")
        if outcome == "stopped":
            contributors = raw.get("contributors")
            if not isinstance(contributors, list) or not all(
                isinstance(row, dict)
                and isinstance(row.get("input_id"), str)
                and isinstance(row.get("completion"), str)
                for row in contributors
            ):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: stopped receipt contributors are malformed",
                )
        elif outcome == "not_current":
            current = raw.get("current_run_id")
            if current is not None and not isinstance(current, str):
                raise MeerkatError(
                    "INVALID_RESPONSE", f"{context}: current_run_id must be a string"
                )
        elif outcome == "not_stoppable":
            if not isinstance(raw.get("state"), str):
                raise MeerkatError(
                    "INVALID_RESPONSE", f"{context}: not_stoppable receipt needs a state"
                )
        else:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: unknown receipt outcome {outcome!r}"
            )
        return cast(WireRunStopReceipt, raw)

    async def _archive(self, session_id: str) -> None:
        await self._request("session/archive", {"session_id": session_id})

    async def _send(self, session_id: str, **kwargs: Any) -> CommsSendResult:
        return await self.send(session_id, **kwargs)

    async def _peers(self, session_id: str) -> dict[str, Any]:
        return await self.peers(session_id)

    # Typed literal aliases mirror the Rust `CommsCommandRequest` enum
    # (`crates/meerkat-core/src/comms.rs`). Invalid discriminator values are rejected
    # at the server's typed-serde boundary — these aliases document the
    # closed-world shape for callers.
    _CommsKind = Literal[
        "input", "peer_message", "peer_lifecycle", "peer_request", "peer_response"
    ]
    _HandlingMode = Literal["queue", "steer"]
    _InputSource = Literal["tcp", "uds", "stdin", "webhook", "rpc"]
    _InputStreamMode = Literal["none", "reserve_interaction"]
    _ResponseStatus = Literal["accepted", "completed", "failed"]
    _PeerLifecycleKind = Literal[
        "mob.peer_added",
        "mob.peer_retired",
        "mob.peer_unwired",
        "mob.dismiss",
        "mob.kickoff_pending",
        "mob.kickoff_starting",
        "mob.kickoff_started",
        "mob.kickoff_callback_pending",
        "mob.kickoff_failed",
        "mob.kickoff_cancelled",
    ]

    async def send(
        self,
        session_id: str,
        *,
        kind: "MeerkatClient._CommsKind",
        to: str | None = None,
        body: str | None = None,
        blocks: list[ContentBlock] | None = None,
        lifecycle_kind: "MeerkatClient._PeerLifecycleKind | None" = None,
        intent: str | None = None,
        params: dict[str, Any] | None = None,
        in_reply_to: str | None = None,
        status: "MeerkatClient._ResponseStatus | None" = None,
        result: Any = None,
        source: "MeerkatClient._InputSource | None" = None,
        stream: "MeerkatClient._InputStreamMode | None" = None,
        allow_self_session: bool | None = None,
        handling_mode: "MeerkatClient._HandlingMode | None" = None,
    ) -> CommsSendResult:
        """Send a typed comms command.

        Mirrors the Rust `CommsCommandRequest` variants:
        - ``kind="input"`` — inject input into the local session.
        - ``kind="peer_message"`` — fire-and-forget peer message.
        - ``kind="peer_lifecycle"`` — one-way peer topology notification.
        - ``kind="peer_request"`` — request/response with correlated reply.
        - ``kind="peer_response"`` — reply to a prior peer request.

        Invalid discriminator values (``source``, ``stream``, ``handling_mode``,
        ``status``) are rejected at the server's typed-serde boundary.
        """
        fields: dict[str, Any] = {
            "to": to,
            "body": body,
            "blocks": blocks,
            "lifecycle_kind": lifecycle_kind,
            "intent": intent,
            "params": params,
            "in_reply_to": in_reply_to,
            "status": status,
            "result": result,
            "source": source,
            "stream": stream,
            "allow_self_session": allow_self_session,
            "handling_mode": handling_mode,
        }
        payload: dict[str, Any] = {"session_id": session_id, "kind": kind}
        payload.update({k: v for k, v in fields.items() if v is not None})
        result = await self._request("comms/send", payload)
        return self._parse_comms_send_result(result)

    async def peers(self, session_id: str) -> dict[str, Any]:
        result = await self._request("comms/peers", {"session_id": session_id})
        return self._parse_comms_peers_result(result)

    @staticmethod
    def _retired_runtime_session_control_error() -> MeerkatError:
        return MeerkatError(
            "METHOD_NOT_FOUND",
            "Retired runtime session control methods are no longer supported by the public RPC surface.",
        )

    @staticmethod
    def _warn_retired_runtime_session_control() -> None:
        warnings.warn(
            "Retired runtime session control methods are deprecated and always fail before transport.",
            DeprecationWarning,
            stacklevel=2,
        )

    async def runtime_status(self, session_id: str) -> None:
        self._warn_retired_runtime_session_control()
        raise self._retired_runtime_session_control_error()

    async def runtime_submit(
        self, session_id: str, input: dict[str, Any] | ContentInput
    ) -> None:
        self._warn_retired_runtime_session_control()
        raise self._retired_runtime_session_control_error()

    async def runtime_submission(self, session_id: str, input_id: str) -> None:
        self._warn_retired_runtime_session_control()
        raise self._retired_runtime_session_control_error()

    async def runtime_submissions(self, session_id: str) -> None:
        self._warn_retired_runtime_session_control()
        raise self._retired_runtime_session_control_error()

    async def runtime_retire(self, session_id: str) -> None:
        self._warn_retired_runtime_session_control()
        raise self._retired_runtime_session_control_error()

    async def runtime_reset(self, session_id: str) -> None:
        self._warn_retired_runtime_session_control()
        raise self._retired_runtime_session_control_error()

    # ---- Live multimodal adapter (`live/*`) ---------------------------
    #
    # Typed wrappers over the `live/*` JSON-RPC surface (enabled when the
    # server configures at least one live transport). Result shapes come from `meerkat-contracts`
    # (regenerated into `meerkat/generated/types.py` as `LiveOpenResult`,
    # `LiveStatusResult`, etc.). I52 + I53.
    #
    # CC5/CC6: `capabilities` and `continuity` on `LiveOpenResult` are now
    # typed wire mirrors:
    #   * `result["capabilities"]` is shaped like
    #     `meerkat.types.WireLiveChannelCapabilities` — a dict with typed
    #     boolean fields (`image_in`, `video_in`, `transcript_supported`,
    #     `barge_in_supported`, `provider_native_resume`, `audio_in`,
    #     `audio_out`, `text_in`, `text_out`).
    #   * `result["continuity"]` is shaped like
    #     `meerkat.types.WireLiveContinuityMode` — a tagged dict with
    #     `mode: "fresh" | "transcript_only" | "degraded" | "provider_native_resume"`.
    #     The `provider_native_resume` variant additionally carries
    #     `provider_session_id: str`.
    # Consumers route on `result["continuity"]["mode"]` and read
    # capability booleans by name. Static type checkers (mypy / pyright)
    # validate field access via the regenerated types in
    # `meerkat.generated.types`.

    async def live_open(
        self,
        session_id: str,
        turning_mode: Literal["provider_managed", "explicit_commit"] | None = None,
        transport: Literal["websocket", "webrtc"] | None = None,
        seed_max_chars: int | None = None,
    ) -> dict[str, Any]:
        """Open a live audio/text channel with model-gated image input.

        Wraps `live/open`.

        Returns a dict shaped like `meerkat.types.LiveOpenResult` with keys
        `channel_id`, `transport`, `capabilities`, and `continuity`, and
        `advisories` when the open went ahead without something (for
        example `"staged_prompt_refused"`: a run-start hook refused the
        session's staged create-time prompt, which stays staged for its first
        text turn). The advisory vocabulary may grow; an unknown advisory is
        passed through as the string the server sent. The
        `capabilities` value is shaped like
        `meerkat.types.WireLiveChannelCapabilities` (typed booleans:
        `audio_in`, `audio_out`, `text_in`, `text_out`, `image_in`,
        `video_in`, `transcript_supported`, `barge_in_supported`,
        `provider_native_resume`). The `continuity` value is shaped like
        `meerkat.types.WireLiveContinuityMode` (tagged on `mode`; the
        `provider_native_resume` variant additionally carries
        `provider_session_id`). CC5/CC6.

        R4-2 (P2): the optional ``turning_mode`` argument selects between
        the provider-managed flow (server VAD owns commits) and the
        explicit-commit flow (client owns commits). The G9 typed text-only
        ``live_commit_input(channel_id, response_modality="text")`` path
        requires ``"explicit_commit"`` because the OpenAI realtime API
        rejects ``input_audio_buffer.commit`` unless the session was
        opened with explicit-commit semantics. Defaults to ``None``,
        which omits the field on the wire — the server treats omitted as
        ``"provider_managed"`` for back-compat.

        ``seed_max_chars`` optionally bounds serialized provider seed messages
        and requests a core-owned, whole-turn suffix. Omitting it preserves
        the full canonical seed. The resolved root prompt is never dropped
        and must fit; an existing compaction summary may be retained as the
        head. Any truncation is reported as degraded continuity. Runtime
        system context and canonical image identity, tombstone, and accounting
        sidecars remain complete outside the message window. When provided,
        the value must be positive; the server rejects zero.
        """
        params: dict[str, Any] = {"session_id": session_id}
        if turning_mode is not None:
            params["turning_mode"] = turning_mode
        if transport is not None:
            params["transport"] = transport
        if seed_max_chars is not None:
            params["seed_max_chars"] = seed_max_chars
        return await self._request("live/open", params)

    async def live_webrtc_answer(
        self,
        channel_id: str,
        token: str,
        offer_sdp: str,
    ) -> dict[str, Any]:
        """Answer a browser-created WebRTC SDP offer for a live channel."""
        return await self._request(
            "live/webrtc/answer",
            {
                "channel_id": channel_id,
                "token": token,
                "offer_sdp": offer_sdp,
            },
        )

    async def live_status(self, channel_id: str) -> dict[str, Any]:
        """Get the status of a live channel. Wraps `live/status`.

        Returns the `LiveStatusResult` shape: `channel_id`, `status`.
        """
        return await self._request("live/status", {"channel_id": channel_id})

    def on_live_notification(
        self, callback: Callable[[LiveNotification], None]
    ) -> Callable[[], None]:
        """Receive the server's channel-scoped ``live/*`` notifications
        (``live/assistant_output_available``, ``live/media_health_requested``,
        ``live/assistant_playback_hint``) as :class:`LiveNotification` values.

        Returns an unsubscribe function. Callbacks run on the reader task and
        must not block. Notifications that arrive with no callback are
        dropped; a method this SDK build does not know is ignored. A raising
        callback does not stop the others or the transport.
        """
        self._live_notification_listeners.append(callback)

        def unsubscribe() -> None:
            if callback in self._live_notification_listeners:
                self._live_notification_listeners.remove(callback)

        return unsubscribe

    def on_consent_notice(
        self, callback: Callable[[ConsentNoticeParams], None]
    ) -> Callable[[], None]:
        """Receive each ``approval/consent_notice``: one recorded R3 human
        consent transition of an approval this connection's approver decides
        (served by a stock governed pipe).

        Returns an unsubscribe function. Callbacks run on the reader task and
        must not block. Notices that arrive with no callback are dropped; a
        malformed one or a kind this SDK build does not know is ignored. A
        raising callback does not stop the others or the transport. A notice
        grants nothing.
        """
        self._consent_notice_listeners.append(callback)

        def unsubscribe() -> None:
            if callback in self._consent_notice_listeners:
                self._consent_notice_listeners.remove(callback)

        return unsubscribe

    def _dispatch_consent_notice(self, params: Any) -> None:
        notice = parse_consent_notice(params)
        if notice is None:
            return
        for callback in list(self._consent_notice_listeners):
            try:
                callback(notice)
            except Exception:  # noqa: BLE001 - a callback fault is its own
                _logger.debug("consent notice callback raised", exc_info=True)

    def _dispatch_live_notification(self, method: str, params: Any) -> None:
        notification = parse_live_notification(method, params)
        if notification is None:
            return
        for callback in list(self._live_notification_listeners):
            try:
                callback(notification)
            except Exception:  # noqa: BLE001 - a callback fault is its own
                _logger.debug("live notification callback raised", exc_info=True)

    async def live_media_health(
        self,
        channel_id: str,
        output_id: str,
        decoded_frames: int,
        audible_frames: int,
        max_rms: float,
    ) -> dict[str, Any]:
        """Report decoded-audio counters for a requested output.

        Wraps `live/media_health`, the answer to a
        `live/media_health_requested` notification. Send raw counters from the
        channel's media start to now; the runtime judges them. Returns the
        `LiveMediaHealthResult` shape: `verdict` (`audible` or `media_fault`)
        and, for a media fault, `reopen_recommended`. On `media_fault` the
        runtime has already closed the channel.
        """
        return await self._request(
            "live/media_health",
            {
                "channel_id": channel_id,
                "output_id": output_id,
                "decoded_frames": decoded_frames,
                "audible_frames": audible_frames,
                "max_rms": max_rms,
            },
        )

    async def live_close(self, channel_id: str) -> LiveCloseResult:
        """Close a live channel. Wraps `live/close`."""
        raw = await self._request("live/close", {"channel_id": channel_id})
        context = "Invalid live/close response"
        raw = self._require_dict(raw, "result", context)
        status = self._require_string_field(raw, "status", context)
        if status != "closed":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported status {status!r}",
            )
        return LiveCloseResult(
            status=cast("LiveCloseStatus", status),
        )

    async def live_send_input_text(self, channel_id: str, text: str) -> dict[str, Any]:
        """Send a text input chunk to a live channel.

        Wraps `live/send_input` with `LiveSendInputParams { channel_id,
        chunk: LiveInputChunkWire::Text { text } }` (the nested-shape form
        per `BREAKING_LIVE_WIRE_FORMAT_V1`).
        """
        return await self._request(
            "live/send_input",
            {
                "channel_id": channel_id,
                "chunk": {"kind": "text", "text": text},
            },
        )

    async def live_send_input_audio(
        self,
        channel_id: str,
        data_base64: str,
        sample_rate_hz: int,
        channels: int,
    ) -> dict[str, Any]:
        """Send a base64-encoded audio chunk to a live channel.

        Wraps `live/send_input` with `LiveSendInputParams { channel_id,
        chunk: LiveInputChunkWire::Audio { data, sample_rate_hz, channels } }`.
        Caller is responsible for encoding the PCM payload as base64; mismatched
        sample rates or channel counts will be rejected by the adapter.
        """
        return await self._request(
            "live/send_input",
            {
                "channel_id": channel_id,
                "chunk": {
                    "kind": "audio",
                    "data": data_base64,
                    "sample_rate_hz": sample_rate_hz,
                    "channels": channels,
                },
            },
        )

    async def live_send_input_image(
        self,
        channel_id: str,
        idempotency_key: str,
        mime: str,
        data_base64: str,
    ) -> dict[str, Any]:
        """Queue a base64-encoded image input chunk on a live channel.

        Wraps `live/send_input` with `LiveSendInputParams { channel_id,
        chunk: LiveInputChunkWire::Image { idempotency_key, mime, data } }`.
        ``idempotency_key`` is a required caller-stable, session-scoped key:
        retrying the same key with the same MIME and bytes is safe, while
        reusing it for different content is rejected. ``mime`` is the IANA
        MIME type; adapter support is provider-specific, and OpenAI Realtime
        currently accepts ``image/png`` and ``image/jpeg``. ``data_base64``
        is the raw image bytes encoded as standard base64.

        A successful result only proves adapter-queue acceptance. A scoped
        adapter/provider rejection may arrive later as ``command_rejected``;
        persistence failure is terminal. Wait for ``user_content_committed``
        carrying the same ``idempotency_key`` before treating the image as
        durable context.

        Check ``live_open(...)["capabilities"]["image_in"]`` before
        sending; adapters or model bindings without image input reject with
        the typed ``LiveAdapterErrorCode::ConfigRejected { reason:
        "image_input_not_implemented" }``.
        """
        return await self._request(
            "live/send_input",
            {
                "channel_id": channel_id,
                "chunk": {
                    "kind": "image",
                    "idempotency_key": idempotency_key,
                    "mime": mime,
                    "data": data_base64,
                },
            },
        )

    async def live_send_input_video_frame(
        self,
        channel_id: str,
        codec: str,
        data_base64: str,
        timestamp_ms: int,
    ) -> dict[str, Any]:
        """Send a base64-encoded video-frame input chunk to a live channel.

        Wraps `live/send_input` with `LiveSendInputParams { channel_id,
        chunk: LiveInputChunkWire::VideoFrame { codec, data,
        timestamp_ms } }`. ``codec`` is the frame encoding (``vp8``,
        ``vp9``, ``h264``, ``image/jpeg`` for keyframe-as-image transports,
        …); ``timestamp_ms`` is the presentation timestamp the adapter
        will stamp into the provider envelope so frames remain ordered.
        Adapters that do not implement video input (today: every provider
        Meerkat ships) reject with the typed
        ``LiveAdapterErrorCode::ConfigRejected { reason:
        "video_frame_input_not_implemented" }``.
        """
        return await self._request(
            "live/send_input",
            {
                "channel_id": channel_id,
                "chunk": {
                    "kind": "video_frame",
                    "codec": codec,
                    "data": data_base64,
                    "timestamp_ms": timestamp_ms,
                },
            },
        )

    async def live_commit_input(
        self,
        channel_id: str,
        response_modality: Literal["audio", "text"] | None = None,
    ) -> dict[str, Any]:
        """Commit any buffered input on a live channel. Wraps `live/commit_input`.

        G9 (P2): the optional ``response_modality`` argument lets the caller
        request a text-only response on an audio-first channel without
        flipping the channel-wide modality. Pass ``"audio"`` (channel
        default for OpenAI realtime) or ``"text"`` to suppress audio output
        for this single response. ``None`` keeps the channel default.
        """
        params: dict[str, Any] = {"channel_id": channel_id}
        if response_modality is not None:
            if response_modality not in ("audio", "text"):
                raise MeerkatError(
                    "INVALID_ARGS",
                    "response_modality must be 'audio' or 'text', "
                    f"got {response_modality!r}",
                )
            params["response_modality"] = {"modality": response_modality}
        return await self._request("live/commit_input", params)

    async def live_interrupt(self, channel_id: str) -> dict[str, Any]:
        """Interrupt the in-progress assistant turn on a live channel.

        Wraps `live/interrupt`.
        """
        return await self._request("live/interrupt", {"channel_id": channel_id})

    async def live_truncate(
        self,
        channel_id: str,
        item_id: str,
        content_index: int,
        audio_played_ms: int,
    ) -> dict[str, Any]:
        """Truncate the assistant output on a live channel at the
        client-tracked playback cursor. Wraps `live/truncate`.
        """
        return await self._request(
            "live/truncate",
            {
                "channel_id": channel_id,
                "item_id": item_id,
                "content_index": content_index,
                "audio_played_ms": audio_played_ms,
            },
        )

    async def live_playback_complete(
        self,
        channel_id: str,
        output_id: str,
    ) -> LivePlaybackCompleteResult:
        """Report completed client playback for one assistant output.

        Wraps ``live/playback_complete``. A successful result means the
        server accepted completion for the exact generated output id.
        """
        raw = await self._request(
            "live/playback_complete",
            {"channel_id": channel_id, "output_id": output_id},
        )
        context = "Invalid live/playback_complete response"
        raw = self._require_dict(raw, "result", context)
        status = self._require_string_field(raw, "status", context)
        if status != "completed":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported status {status!r}",
            )
        return LivePlaybackCompleteResult(
            status=cast("LivePlaybackCompleteStatus", status),
        )

    async def live_refresh(self, channel_id: str) -> LiveRefreshResult:
        """Apply mutable session config (instructions / tools / audio) to an
        open live channel. Wraps ``live/refresh``.

        **Does NOT replay canonical history.** Refresh enqueues a single
        ``session.update`` carrying the latest projection snapshot's mutable
        config fields. History seeding is owned by ``live/open``; refresh is
        config-only by design — re-seeding the transcript on every refresh
        would compound the provider conversation by N+1 every call.

        Close and reopen to change model or provider identity or replay rewritten
        history. Refresh does not make those changes in place.

        A ``status`` of ``"queued"`` means the host accepted the command. This SDK
        rejects a missing or unknown status.
        Queue acceptance does not confirm that the provider applied the update.
        Neither the WebSocket nor the WebRTC data channel sends a refresh success
        receipt. A scoped ``command_rejected`` can arrive without closing the channel.
        A terminal adapter error closes the channel without forwarding that error
        observation. A disconnect alone does not identify the cause.
        """
        raw = await self._request(
            "live/refresh",
            {"channel_id": channel_id},
        )
        context = "Invalid live/refresh response"
        raw = self._require_dict(raw, "result", context)
        status = self._require_string_field(raw, "status", context)
        if status != "queued":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported status {status!r}",
            )
        return LiveRefreshResult(
            status=cast("LiveRefreshStatus", status),
        )

    @staticmethod
    def parse_live_observation(raw: dict[str, Any]) -> dict[str, Any]:
        """Type-narrow an inbound live-adapter observation against
        :class:`meerkat.types.WireLiveAdapterObservation`.

        Observations are streamed as JSON objects on the live-channel WS
        transport returned by ``live/open``. Each object carries an
        internally-tagged ``observation`` discriminator (``ready``,
        ``assistant_audio_chunk``, ``command_rejected``, …). The Meerkat
        SDK does not own the WS transport (the browser/Python client opens
        the URL from ``LiveOpenResult.transport`` directly), so this helper
        is a no-op cast that exists so callers can type-narrow inbound
        frames against the regenerated ``WireLiveAdapterObservation``
        TypedDict union without copying the discriminator wiring.

        Example:
            obs = MeerkatClient.parse_live_observation(json.loads(frame))
            if obs["observation"] == "assistant_audio_chunk":
                # Type-narrowed: obs["item_id"], obs["response_id"],
                # obs["content_index"] are all known optional str / int.
                truncate_at(obs.get("item_id"), obs.get("content_index"))
            elif obs["observation"] == "command_rejected":
                # Typed channel-survives error (R5-9).
                handle_rejection(obs["code"], obs["message"])

        FIX-SDK-OBS: closes the verifier gap that left
        ``WireLiveAdapterObservation`` invisible at the SDK boundary.
        Validation is deferred to the static type checker (mypy /
        pyright); the helper raises ``ValueError`` only if the
        ``observation`` discriminator is missing.
        """
        if not isinstance(raw, dict):
            raise ValueError("live observation must be a JSON object")
        if "observation" not in raw:
            raise ValueError("live observation missing `observation` discriminator")
        return raw

    async def mob_ensure_member(
        self, mob_id: str, spec: dict[str, Any]
    ) -> dict[str, Any]:
        """Idempotent spawn: spawns the member or returns the existing entry.

        Wraps `mob/ensure_member`.
        """
        return await self._request(
            "mob/ensure_member",
            {"mob_id": mob_id, "spec": spec},
        )

    async def mob_reconcile(
        self,
        mob_id: str,
        desired: list[dict[str, Any]],
        options: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        """Declarative reconcile: converge roster to the desired spec list.

        Wraps `mob/reconcile`. A mob that does not run (stopped, completed
        or destroyed) refuses it with an error, as it refuses a spawn, and
        spawns or retires nothing; resume a stopped mob first.
        """
        params: dict[str, Any] = {"mob_id": mob_id, "desired": desired}
        if options is not None:
            params["options"] = options
        return await self._request("mob/reconcile", params)

    async def mob_list_members_matching(
        self, mob_id: str, filter: dict[str, Any]
    ) -> dict[str, Any]:
        """Label-filtered member listing. Wraps `mob/list_members_matching`."""
        return await self._request(
            "mob/list_members_matching",
            {"mob_id": mob_id, "filter": filter},
        )

    # -- Transport ---------------------------------------------------------

    async def _request_impl(self, method: str, params: dict[str, Any]) -> Any:
        if not self._process or not self._process.stdin or not self._dispatcher:
            raise MeerkatError("NOT_CONNECTED", "Client not connected")
        fault = self._dispatcher.transport_fault
        if fault is not None:
            # The read loop has terminated the transport (corrupted frame /
            # closed stream): fail closed with the recorded typed fault instead
            # of writing into a condemned stream and awaiting a response no
            # read loop will deliver.
            raise fault
        self._request_id += 1
        request_id = self._request_id
        request = {
            "jsonrpc": "2.0",
            "id": request_id,
            "method": method,
            "params": params,
        }
        response_future = self._dispatcher.expect_response(request_id)
        try:
            self._process.stdin.write((json.dumps(request) + "\n").encode())
            await self._process.stdin.drain()
        except (BrokenPipeError, ConnectionResetError) as exc:
            # The child closed its stdin: it has exited or is exiting. The read
            # loop owns the typed fault for that (CONNECTION_CLOSED with the
            # stderr tail explaining the exit) and fails `response_future` when
            # stdout reaches EOF, which follows the pipe reset. Winning the
            # race on the write side must not leak the raw OSError over it.
            if self._dispatcher.transport_fault is not None:
                raise self._dispatcher.transport_fault from exc
            return await response_future
        return await response_future

    # -- Binary resolution -------------------------------------------------
    #
    # MEERKAT_BIN_PATH, an explicit rkat_path and rkat-rpc on PATH are the
    # caller's own binaries and run as given. Only the auto-downloaded release
    # binary is verified, against the digests this package pins.

    async def _resolve_rkat_binary(self, requested_path: str) -> tuple[str, bool]:
        override = os.environ.get("MEERKAT_BIN_PATH")
        if override:
            override = override.strip()
            if not override:
                raise MeerkatError(
                    "BINARY_NOT_FOUND", "MEERKAT_BIN_PATH is set to an empty path."
                )
            candidate = self._resolve_candidate_path(override)
            if candidate is None:
                raise MeerkatError(
                    "BINARY_NOT_FOUND",
                    f"Binary not found at MEERKAT_BIN_PATH='{override}'. Set MEERKAT_BIN_PATH to a valid executable.",
                )
            return str(candidate), Path(candidate).name == "rkat"

        if requested_path != _MEERKAT_BINARY:
            candidate = self._resolve_candidate_path(requested_path)
            if candidate is None:
                raise MeerkatError(
                    "BINARY_NOT_FOUND",
                    f"Binary not found at '{requested_path}'. Set rkat_path to a valid path or use MEERKAT_BIN_PATH.",
                )
            return str(candidate), Path(candidate).name == "rkat"

        candidate = self._resolve_candidate_path(_MEERKAT_BINARY)
        if candidate is not None:
            return str(candidate), False

        # Current rkat treats "rpc" as a prompt. Only an explicit legacy
        # selection above may use that subcommand.
        return await self._download_rkat_rpc_binary(), False

    @staticmethod
    def _resolve_candidate_path(command_or_path: str) -> str | None:
        if "/" in command_or_path or "\\" in command_or_path:
            # Keep a leading "./" so exec uses the file we checked instead
            # of searching PATH. Preserve the caller's symlink name too.
            candidate = os.path.expanduser(command_or_path)
            return candidate if os.path.isfile(candidate) else None
        return shutil.which(command_or_path)

    @staticmethod
    def _platform_target(
        system: str | None = None, machine: str | None = None
    ) -> tuple[str, str, str]:
        system = (platform.system() if system is None else system).lower()
        machine = (platform.machine() if machine is None else machine).lower()
        if system == "darwin":
            target = {
                "arm64": "aarch64-apple-darwin",
                "aarch64": "aarch64-apple-darwin",
                "x86_64": "x86_64-apple-darwin",
                "amd64": "x86_64-apple-darwin",
            }.get(machine)
            if target is None:
                raise MeerkatError(
                    "UNSUPPORTED_PLATFORM",
                    f"Unsupported macOS architecture '{machine}'",
                )
            return target, "tar.gz", _MEERKAT_BINARY
        if system == "linux":
            if machine in {"x86_64", "amd64"}:
                return "x86_64-unknown-linux-gnu", "tar.gz", _MEERKAT_BINARY
            if machine in {"aarch64", "arm64"}:
                return "aarch64-unknown-linux-gnu", "tar.gz", _MEERKAT_BINARY
            raise MeerkatError(
                "UNSUPPORTED_PLATFORM", f"Unsupported Linux architecture '{machine}'."
            )
        if system == "windows":
            if machine in {"x86_64", "amd64"}:
                return "x86_64-pc-windows-msvc", "zip", f"{_MEERKAT_BINARY}.exe"
            raise MeerkatError(
                "UNSUPPORTED_PLATFORM", f"Unsupported Windows architecture '{machine}'."
            )
        raise MeerkatError("UNSUPPORTED_PLATFORM", f"Unsupported platform '{system}'.")

    @staticmethod
    def _rkat_rpc_release_asset(
        version: str, target: str, archive_ext: str
    ) -> tuple[str, str]:
        """The release asset name and download URL for one target.

        Release assets are ``rkat-rpc-<version>-<target>.<ext>`` (no ``v``)
        under the ``v<version>`` tag.
        """
        artifact = f"{_MEERKAT_BINARY}-{version}-{target}.{archive_ext}"
        return artifact, MeerkatClient._rkat_rpc_release_url(version, artifact)

    @staticmethod
    def _rkat_rpc_release_url(version: str, artifact: str) -> str:
        owner, repo = _MEERKAT_REPO
        return f"https://github.com/{owner}/{repo}/releases/download/v{version}/{artifact}"

    @staticmethod
    def _pinned_rkat_rpc_archive(
        version: str, target: str, artifact: str
    ) -> tuple[str, str]:
        """The pinned archive and binary sha256 of one release asset.

        Only a package built by the release workflow pins them (see
        ``meerkat._rkat_rpc_digests``); without them the SDK refuses to
        download anything.
        """
        digests = _rkat_rpc_digests.RKAT_RPC_DIGESTS
        archives = digests.get("archives") if digests.get("version") == version else None
        entry = archives.get(target) if isinstance(archives, dict) else None
        if (
            not isinstance(entry, dict)
            or entry.get("asset") != artifact
            or not _is_sha256_hex(entry.get("archive_sha256"))
            or not _is_sha256_hex(entry.get("binary_sha256"))
        ):
            url = MeerkatClient._rkat_rpc_release_url(version, artifact)
            raise MeerkatError(
                "BINARY_DIGEST_UNAVAILABLE",
                f"This meerkat-sdk package pins no release digest for {artifact}, so "
                f"it will not download {_MEERKAT_BINARY}: only packages built by the "
                "release workflow pin one, and source or git installs do not. Install "
                f"{_MEERKAT_BINARY} {version} yourself (the release archive is {url}) "
                "and put it on PATH, or set MEERKAT_BIN_PATH or rkat_path to a binary "
                "you trust.",
            )
        return entry["archive_sha256"], entry["binary_sha256"]

    @staticmethod
    def _host_libc() -> tuple[str | None, tuple[int, int] | None]:
        """The C library of this Linux host: ``("glibc", (major, minor))``,
        ``("musl", None)``, or ``(None, None)`` when it cannot be told."""
        try:
            described = os.confstr("CS_GNU_LIBC_VERSION")
        except (AttributeError, ValueError, OSError):
            described = None
        if described and described.startswith("glibc "):
            parts = described.split()[1].split(".")
            try:
                return "glibc", (int(parts[0]), int(parts[1]))
            except (ValueError, IndexError):
                return "glibc", None
        try:
            if any(Path("/lib").glob("ld-musl-*")):
                return "musl", None
        except OSError:
            pass
        return None, None

    @staticmethod
    def _require_supported_libc(target: str) -> None:
        """Refuse a Linux host the release binary cannot run on, before any
        download: musl, or a glibc older than the release is built against.
        A host whose C library cannot be told is not refused."""
        if not target.endswith("-unknown-linux-gnu"):
            return
        family, version = MeerkatClient._host_libc()
        if family == "musl":
            raise _libc_unsupported("musl, not glibc")
        if family == "glibc" and version is not None and version < _RKAT_RPC_GLIBC_FLOOR:
            raise _libc_unsupported(f"glibc {version[0]}.{version[1]}")

    @staticmethod
    def _fetch_rkat_rpc_archive(url: str, destination: Path) -> str:
        """Download one release archive to ``destination``; return its sha256.

        HTTPS only, redirects included. The body goes to disk in pieces while
        its sha256 is taken, so it is never held whole in memory. A transport
        fault the SDK can detect, a cut-off body included, is a download
        failure and never reaches the digest check as tamper; a body over the
        size cap is refused, by its declared length before anything is read.
        Every read is bounded at one byte past what the cap still allows. A
        staging file that cannot be written (a full disk) is reported as that,
        with its place, and not as a failed connection.
        """
        if urllib.parse.urlsplit(url).scheme != "https":
            raise MeerkatError(
                "BINARY_DOWNLOAD_FAILED",
                f"Refusing to download {_MEERKAT_BINARY} over a non-HTTPS URL: {url}",
            )
        limit = _RKAT_RPC_ARCHIVE_MAX_BYTES
        opener = urllib.request.build_opener(_HttpsOnlyRedirectHandler)
        digest = hashlib.sha256()
        received = 0
        try:
            with opener.open(url, timeout=30) as response:
                declared = response.headers.get("Content-Length", "")
                # Only up to 20 ASCII digits declare a length, else it counts
                # as undeclared, as http.client treats a length it cannot
                # read: str.isdigit() also admits digits int() reads
                # differently or not at all, and int() refuses more than 4300.
                if not (declared.isascii() and declared.isdigit() and len(declared) <= 20):
                    expected = None
                elif int(declared) > limit:
                    raise _archive_too_large(url)
                else:
                    expected = int(declared)
                with _staged_download(url, destination) as write:
                    while received <= limit:
                        piece = response.read(
                            min(_RKAT_RPC_DOWNLOAD_PIECE_BYTES, limit + 1 - received)
                        )
                        if not piece:
                            break
                        received += len(piece)
                        digest.update(piece)
                        write(piece)
                # A bounded read can return a cut-off body without an error,
                # so the length check is what catches it.
                if expected is not None and received != expected:
                    raise MeerkatError(
                        "BINARY_DOWNLOAD_FAILED",
                        f"Failed to download {_MEERKAT_BINARY} from {url}: the "
                        f"connection closed after {received} of {declared} bytes",
                    )
        except (URLError, OSError, http.client.HTTPException) as exc:
            raise MeerkatError(
                "BINARY_DOWNLOAD_FAILED",
                f"Failed to download {_MEERKAT_BINARY} from {url}: {exc}",
            ) from exc
        if received > limit:
            raise _archive_too_large(url)
        return digest.hexdigest()

    @staticmethod
    async def _download_rkat_rpc_binary() -> str:
        """This SDK version's release ``rkat-rpc``, verified before it can run.

        The download is staged beside the cache entry and must match its
        pinned sha256 before it is opened. It is then read once, for the one
        binary it may hold (see ``meerkat._release_archive``), and that binary
        must match its own pin before it is installed. A cached binary is
        re-verified on every reuse; one that no longer matches is deleted and
        refused.
        """
        target, archive_ext, binary_name = MeerkatClient._platform_target()
        MeerkatClient._require_supported_libc(target)
        version = CONTRACT_VERSION
        artifact, url = MeerkatClient._rkat_rpc_release_asset(
            version, target, archive_ext
        )
        archive_sha256, binary_sha256 = MeerkatClient._pinned_rkat_rpc_archive(
            version, target, artifact
        )
        release = _RkatRpcRelease(
            artifact=artifact,
            url=url,
            archive_ext=archive_ext,
            binary_name=binary_name,
            archive_sha256=archive_sha256,
            binary_sha256=binary_sha256,
        )
        cached = _MEERKAT_BINARY_CACHE_ROOT / f"v{version}" / target / binary_name
        if cached.exists():
            await asyncio.to_thread(MeerkatClient._verify_cached_rkat_rpc, release, cached)
            return str(cached)
        return await asyncio.to_thread(MeerkatClient._install_rkat_rpc, release, cached)

    @staticmethod
    def _verify_cached_rkat_rpc(release: _RkatRpcRelease, cached: Path) -> None:
        try:
            actual = _sha256_file(cached)
        except OSError as exc:
            raise MeerkatError(
                "BINARY_DOWNLOAD_FAILED",
                f"Could not read the cached {release.binary_name} at {cached}: {exc}",
            ) from exc
        if actual == release.binary_sha256:
            return
        try:
            cached.unlink()
            outcome = "it was removed, and the next connect downloads a verified copy"
        except OSError as exc:
            outcome = f"it could not be removed ({exc}); delete it before retrying"
        raise BinaryIntegrityError(
            f"The cached {cached} does not match the sha256 this SDK pins for the "
            f"{release.binary_name} in {release.artifact}; {outcome}.",
            asset=release.artifact,
            path=str(cached),
            expected_sha256=release.binary_sha256,
            actual_sha256=actual,
        )

    @staticmethod
    def _install_rkat_rpc(release: _RkatRpcRelease, cached: Path) -> str:
        # Stage beside the cache entry: the download, then the one binary read
        # out of it. Each is checked against its own pin, and only then is the
        # binary moved into place in one rename. The staging directory is
        # removed whatever happens; one that cannot be removed fails nothing
        # (see _remove_staging).
        cached.parent.mkdir(parents=True, exist_ok=True)
        staging = Path(tempfile.mkdtemp(dir=cached.parent, prefix=".download-"))
        try:
            archive = staging / release.artifact
            actual = MeerkatClient._fetch_rkat_rpc_archive(release.url, archive)
            if actual != release.archive_sha256:
                raise BinaryIntegrityError(
                    f"The downloaded {release.artifact} does not match the sha256 this "
                    "SDK pins for it; it was discarded without being extracted.",
                    asset=release.artifact,
                    path=None,
                    expected_sha256=release.archive_sha256,
                    actual_sha256=actual,
                )
            staged = staging / release.binary_name
            try:
                actual = _release_archive.extract_release_binary(
                    archive,
                    release.archive_ext,
                    release.binary_name,
                    staged,
                    _RKAT_RPC_BINARY_MAX_BYTES,
                )
            except _release_archive.ReleaseArchiveError as error:
                raise _archive_refused(release, error) from error
            except _release_archive.ReleaseBinaryWriteError as error:
                raise _binary_not_written(release, error) from error
            if actual != release.binary_sha256:
                raise BinaryIntegrityError(
                    f"The {release.binary_name} in {release.artifact} does not match "
                    "the sha256 this SDK pins for it; it was not installed.",
                    asset=release.artifact,
                    path=None,
                    expected_sha256=release.binary_sha256,
                    actual_sha256=actual,
                )
            if os.name != "nt":
                staged.chmod(0o755)
            staged.replace(cached)
        finally:
            _remove_staging(staging)
        return str(cached)

    # -- Helpers -----------------------------------------------------------

    @staticmethod
    def _build_args(
        legacy: bool,
        *,
        isolated: bool,
        realm_id: str | None,
        instance_id: str | None,
        realm_backend: str | None,
        state_root: str | None,
        context_root: str | None,
        user_config_root: str | None,
        live_ws: bool,
        live_webrtc: bool,
    ) -> list[str]:
        if legacy:
            return ["rpc"]
        args: list[str] = []
        if live_ws:
            args.extend(["--live-ws", "127.0.0.1:0"])
        if live_webrtc:
            args.append("--live-webrtc")
        if isolated:
            args.append("--isolated")
        if realm_id:
            args.extend(["--realm", realm_id])
        if instance_id:
            args.extend(["--instance", instance_id])
        if realm_backend:
            args.extend(["--realm-backend", realm_backend])
        if state_root:
            args.extend(["--state-root", state_root])
        if context_root:
            args.extend(["--context-root", context_root])
        if user_config_root:
            args.extend(["--user-config-root", user_config_root])
        return args

    @staticmethod
    def _build_create_params(
        prompt: str | list[ContentBlock],
        *,
        injected_context: list[str | list[ContentBlock]] | None = None,
        transient_turn_context: str | None = None,
        model: str | None = None,
        provider: str | None = None,
        auth_binding: dict[str, str] | None = None,
        system_prompt: SystemPromptOverride | None = None,
        max_tokens: int | None = None,
        output_schema: dict[str, Any] | None = None,
        structured_output_retries: int | None = None,
        hooks_override: dict[str, Any] | None = None,
        enable_builtins: bool | None = None,
        enable_shell: bool | None = None,
        enable_memory: bool | None = None,
        enable_schedule: bool | None = None,
        enable_workgraph: bool | None = None,
        enable_mob: bool | None = None,
        enable_web_search: bool | None = None,
        keep_alive: bool | None = None,
        comms_name: str | None = None,
        peer_meta: dict[str, Any] | None = None,
        budget_limits: dict[str, Any] | None = None,
        provider_params: dict[str, Any] | None = None,
        reasoning_effort: ReasoningEffortLevel | None = None,
        preload_skills: list[SkillRef] | None = None,
        skill_refs: list[SkillRef] | None = None,
        labels: dict[str, str] | None = None,
        additional_instructions: list[str] | None = None,
        app_context: dict[str, Any] | None = None,
        shell_env: dict[str, str] | None = None,
        external_tools: list[dict[str, Any]] | None = None,
        grant_gated_tools: dict[str, list[str]] | None = None,
    ) -> CreateSessionParams:
        params: CreateSessionParams = {"prompt": prompt}
        if injected_context is not None:
            params["injected_context"] = injected_context
        if transient_turn_context is not None:
            params["transient_turn_context"] = transient_turn_context
        if model:
            params["model"] = model
        if provider:
            params["provider"] = provider
        if auth_binding is not None:
            params["auth_binding"] = auth_binding
        if system_prompt is not None:
            params["system_prompt"] = system_prompt
        if max_tokens:
            params["max_tokens"] = max_tokens
        if output_schema is not None:
            params["output_schema"] = output_schema
        if structured_output_retries is not None:
            params["structured_output_retries"] = structured_output_retries
        if hooks_override is not None:
            params["hooks_override"] = hooks_override
        if enable_builtins is not None:
            params["enable_builtins"] = enable_builtins
        if enable_shell is not None:
            params["enable_shell"] = enable_shell
        if enable_memory is not None:
            params["enable_memory"] = enable_memory
        if enable_schedule is not None:
            params["enable_schedule"] = enable_schedule
        if enable_workgraph is not None:
            params["enable_workgraph"] = enable_workgraph
        if enable_mob is not None:
            params["enable_mob"] = enable_mob
        if enable_web_search is not None:
            params["enable_web_search"] = enable_web_search
        if keep_alive is not None:
            params["keep_alive"] = keep_alive
        if comms_name:
            params["comms_name"] = comms_name
        if peer_meta is not None:
            params["peer_meta"] = peer_meta
        if budget_limits is not None:
            params["budget_limits"] = budget_limits
        if provider_params is not None:
            params["provider_params"] = provider_params
        if reasoning_effort is not None:
            params["reasoning_effort"] = reasoning_effort
        if preload_skills is not None:
            params["preload_skills"] = _skill_keys_to_wire(preload_skills)
        wire_refs = _skill_refs_to_wire(skill_refs)
        if wire_refs is not None:
            params["skill_refs"] = wire_refs
        if labels is not None:
            params["labels"] = labels
        if additional_instructions is not None:
            params["additional_instructions"] = additional_instructions
        if app_context is not None:
            params["app_context"] = app_context
        if shell_env is not None:
            params["shell_env"] = shell_env
        if external_tools is not None:
            params["external_tools"] = external_tools
        if grant_gated_tools is not None:
            params["grant_gated_tools"] = grant_gated_tools
        return params

    @staticmethod
    def _parse_wire_capability_status(raw: Any, context: str) -> str:
        # CapabilityStatus is an externally-tagged Rust enum: either the bare
        # string "Available", or a single-key dict like
        # {"DisabledByPolicy": {...}} / {"NotCompiled": {...}} /
        # {"NotSupportedByProtocol": {...}}. We do NOT whitelist variants (the
        # capability vocabulary evolves), but we fail closed on an absent or
        # otherwise unparseable status rather than fabricating a permissive
        # "Available" default.
        if isinstance(raw, str) and raw:
            return raw
        if isinstance(raw, dict) and raw:
            first_key = next(iter(raw), None)
            if isinstance(first_key, str) and first_key:
                return first_key
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: missing or invalid capability status",
        )

    @staticmethod
    def _parse_wire_handling_mode(raw: Any, context: str) -> str:
        if isinstance(raw, str) and raw in {"queue", "steer"}:
            return raw
        raise MeerkatError("INVALID_RESPONSE", context)

    @staticmethod
    def _parse_wire_respawn_outcome(raw: Any, context: str) -> str:
        if isinstance(raw, str) and raw in {"completed", "topology_restore_failed"}:
            return raw
        raise MeerkatError("INVALID_RESPONSE", context)

    @staticmethod
    def _parse_wire_append_system_context_status(raw: Any, context: str) -> str:
        if isinstance(raw, str) and raw in {"applied", "duplicate"}:
            return raw
        raise MeerkatError("INVALID_RESPONSE", context)

    @staticmethod
    def _parse_mob_peer_connectivity_snapshot(
        raw: Any, context: str
    ) -> MobPeerConnectivitySnapshot:
        if not isinstance(raw, dict):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: peer_connectivity.snapshot must be object",
            )
        unreachable_raw = raw.get("unreachable_peers")
        unreachable_peers: list[MobUnreachablePeer] = []
        if unreachable_raw is not None:
            if not isinstance(unreachable_raw, list):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: peer_connectivity.snapshot.unreachable_peers must be array",
                )
            for entry in unreachable_raw:
                if not isinstance(entry, dict):
                    raise MeerkatError(
                        "INVALID_RESPONSE",
                        f"{context}: peer_connectivity.snapshot.unreachable_peers "
                        "entry must be object",
                    )
                peer_entry: MobUnreachablePeer = {
                    "peer": MeerkatClient._require_string_field(entry, "peer", context),
                }
                reason = MeerkatClient._optional_string_field(entry, "reason", context)
                if reason is not None:
                    peer_entry["reason"] = reason
                unreachable_peers.append(peer_entry)
        return {
            "reachable_peer_count": MeerkatClient._require_non_negative_integer_field(
                raw,
                "reachable_peer_count",
                context,
                "peer_connectivity.snapshot.reachable_peer_count",
            ),
            "unknown_peer_count": MeerkatClient._require_non_negative_integer_field(
                raw,
                "unknown_peer_count",
                context,
                "peer_connectivity.snapshot.unknown_peer_count",
            ),
            "unreachable_peers": unreachable_peers,
        }

    @staticmethod
    def _parse_mob_peer_connectivity(
        raw: Any, context: str
    ) -> MobPeerConnectivity | None:
        """Fail-closed parser for the tri-state ``peer_connectivity``
        projection. Switches on the variant ``status`` tag and raises on any
        unknown tag rather than coalescing it into a permissive default.
        Absent connectivity (the field was omitted) yields ``None``. Mirrors
        the web SDK ``parseMobPeerConnectivity``.
        """
        if raw is None:
            return None
        if not isinstance(raw, dict):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: peer_connectivity must be object",
            )
        status = raw.get("status")
        if status == "not_applicable":
            return {"status": "not_applicable"}
        if status == "probe_timed_out":
            return {"status": "probe_timed_out"}
        if status == "known":
            return {
                "status": "known",
                "snapshot": MeerkatClient._parse_mob_peer_connectivity_snapshot(
                    raw.get("snapshot"), context
                ),
            }
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: unknown peer_connectivity status {status!r}",
        )

    @staticmethod
    def _require_schedule_literal(
        raw: dict[str, Any],
        field: str,
        allowed: tuple[str, ...],
        context: str,
    ) -> str:
        value = MeerkatClient._require_string_field(raw, field, context)
        if value not in allowed:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: invalid {field} {value!r}",
            )
        return value

    @staticmethod
    def _parse_schedule_misfire_policy(raw: Any, context: str) -> dict[str, Any]:
        policy = MeerkatClient._require_dict(raw, "misfire_policy", context)
        kind = MeerkatClient._require_schedule_literal(
            policy, "type", ("skip", "catch_up_within"), context
        )
        if kind == "catch_up_within":
            MeerkatClient._require_non_negative_integer_field(
                policy, "window_seconds", context
            )
        return policy

    @staticmethod
    def _parse_schedule_labels(raw: Any, context: str) -> dict[str, str]:
        if not isinstance(raw, dict):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: labels must be object")
        labels: dict[str, str] = {}
        for key, value in raw.items():
            if not isinstance(key, str) or not isinstance(value, str):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: labels must contain only string values",
                )
            labels[key] = value
        return labels

    @staticmethod
    def _parse_schedule_string_array(
        raw: dict[str, Any], field: str, context: str
    ) -> list[str]:
        # The public Rust projection uses `serde(default,
        # skip_serializing_if = "BTreeSet::is_empty")`: omission therefore
        # means the canonical empty set, while an explicitly present `null`
        # (or any other non-array shape) is malformed wire data.
        if field not in raw:
            return []
        values = MeerkatClient._require_list_field(raw, field, context)
        parsed: list[str] = []
        for index, value in enumerate(values):
            if not isinstance(value, str) or not value:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: {field}[{index}] must be string",
                )
            parsed.append(value)
        return parsed

    @staticmethod
    def _parse_schedule_record(raw: Any, context: str) -> ScheduleRecord:
        raw = MeerkatClient._require_dict(raw, "response", context)
        phase = MeerkatClient._require_schedule_literal(
            raw, "phase", ("active", "paused", "deleted"), context
        )
        overlap_policy = MeerkatClient._require_schedule_literal(
            raw,
            "overlap_policy",
            ("allow_concurrent", "skip_if_running"),
            context,
        )
        missing_target_policy = MeerkatClient._require_schedule_literal(
            raw,
            "missing_target_policy",
            ("skip", "mark_misfired"),
            context,
        )
        return cast(
            ScheduleRecord,
            {
                "schedule_id": MeerkatClient._require_string_field(
                    raw, "schedule_id", context
                ),
                "phase": phase,
                "revision": MeerkatClient._require_non_negative_integer_field(
                    raw, "revision", context
                ),
                "trigger": MeerkatClient._require_dict(
                    raw.get("trigger"), "trigger", context
                ),
                "target": MeerkatClient._require_dict(
                    raw.get("target"), "target", context
                ),
                "misfire_policy": MeerkatClient._parse_schedule_misfire_policy(
                    raw.get("misfire_policy"), context
                ),
                "overlap_policy": overlap_policy,
                "missing_target_policy": missing_target_policy,
                "next_occurrence_ordinal": (
                    MeerkatClient._require_non_negative_integer_field(
                        raw, "next_occurrence_ordinal", context
                    )
                ),
                "planning_horizon_days": (
                    MeerkatClient._require_non_negative_integer_field(
                        raw, "planning_horizon_days", context
                    )
                ),
                "planning_horizon_occurrences": (
                    MeerkatClient._require_non_negative_integer_field(
                        raw, "planning_horizon_occurrences", context
                    )
                ),
                "created_at_utc": MeerkatClient._require_string_field(
                    raw, "created_at_utc", context
                ),
                "updated_at_utc": MeerkatClient._require_string_field(
                    raw, "updated_at_utc", context
                ),
                "labels": (
                    MeerkatClient._parse_schedule_labels(raw["labels"], context)
                    if "labels" in raw
                    else {}
                ),
                "superseded_ack_ids": (
                    MeerkatClient._parse_schedule_string_array(
                        raw, "superseded_ack_ids", context
                    )
                ),
                "name": MeerkatClient._optional_string_field(raw, "name", context),
                "description": MeerkatClient._optional_string_field(
                    raw, "description", context
                ),
                "planning_cursor_utc": MeerkatClient._optional_string_field(
                    raw, "planning_cursor_utc", context
                ),
                "deleted_at_utc": MeerkatClient._optional_string_field(
                    raw, "deleted_at_utc", context
                ),
                "expires_at_utc": MeerkatClient._optional_string_field(
                    raw, "expires_at_utc", context
                ),
                "ended": MeerkatClient._parse_schedule_ended(raw, context),
                # Open on a read: a choice a later release added is kept
                # as it came, and the rest of the schedule reads.
                "overdue": MeerkatClient._optional_string_field(
                    raw, "overdue", context
                ),
                "read_at_wake": MeerkatClient._parse_schedule_wake_references(
                    raw, context
                ),
                "condition": MeerkatClient._optional_string_field(
                    raw, "condition", context
                ),
                "successor": MeerkatClient._optional_string_field(
                    raw, "successor", context
                ),
            },
        )

    @staticmethod
    def _parse_schedule_wake_references(
        raw: dict[str, Any], context: str
    ) -> list[dict[str, Any]] | None:
        """What a schedule's wakes read, where the answer carries a list.

        Open on a read: each reference is an object with a string ``kind``,
        and a kind a later release added is kept as it came.
        """
        references = raw.get("read_at_wake")
        if references is None:
            return None
        if not isinstance(references, list):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: read_at_wake must be a list"
            )
        for reference in references:
            if not isinstance(reference, dict) or not isinstance(
                reference.get("kind"), str
            ):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: a read_at_wake reference must be an object "
                    "with a string kind",
                )
        return references

    @staticmethod
    def _parse_schedule_ended(
        raw: dict[str, Any], context: str
    ) -> dict[str, Any] | None:
        """The end of a schedule, where the answer carries one.

        The reason is an open vocabulary (``spent``, ``expired``, and what
        a later release adds), so it is read as a string and not narrowed.
        """
        if raw.get("ended") is None:
            return None
        ended = MeerkatClient._require_dict(raw["ended"], "ended", context)
        MeerkatClient._require_string_field(ended, "reason", context)
        MeerkatClient._require_string_field(ended, "at_utc", context)
        return ended

    @staticmethod
    def _parse_schedule_occurrence(raw: Any, context: str) -> ScheduleOccurrenceRecord:
        raw = MeerkatClient._require_dict(raw, "response", context)
        phase = MeerkatClient._require_schedule_literal(
            raw,
            "phase",
            (
                "pending",
                "claimed",
                "dispatching",
                "awaiting_completion",
                "completed",
                "skipped",
                "misfired",
                "superseded",
                "delivery_failed",
            ),
            context,
        )
        overlap_policy = MeerkatClient._require_schedule_literal(
            raw,
            "overlap_policy",
            ("allow_concurrent", "skip_if_running"),
            context,
        )
        missing_target_policy = MeerkatClient._require_schedule_literal(
            raw,
            "missing_target_policy",
            ("skip", "mark_misfired"),
            context,
        )
        superseded_by_revision = raw.get("superseded_by_revision")
        if superseded_by_revision is not None:
            superseded_by_revision = MeerkatClient._require_non_negative_integer_field(
                raw, "superseded_by_revision", context
            )
        missed_due_times = raw.get("missed_due_times")
        if missed_due_times is not None:
            missed_due_times = MeerkatClient._require_non_negative_integer_field(
                raw, "missed_due_times", context
            )
        condition_not_met = raw.get("condition_not_met")
        if condition_not_met is not None and not isinstance(condition_not_met, bool):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: condition_not_met must be a boolean",
            )
        return cast(
            ScheduleOccurrenceRecord,
            {
                "occurrence_id": MeerkatClient._require_string_field(
                    raw, "occurrence_id", context
                ),
                "schedule_id": MeerkatClient._require_string_field(
                    raw, "schedule_id", context
                ),
                "schedule_revision": (
                    MeerkatClient._require_non_negative_integer_field(
                        raw, "schedule_revision", context
                    )
                ),
                "occurrence_ordinal": (
                    MeerkatClient._require_non_negative_integer_field(
                        raw, "occurrence_ordinal", context
                    )
                ),
                "phase": phase,
                "due_at_utc": MeerkatClient._require_string_field(
                    raw, "due_at_utc", context
                ),
                "trigger_snapshot": MeerkatClient._require_dict(
                    raw.get("trigger_snapshot"), "trigger_snapshot", context
                ),
                "target_snapshot": MeerkatClient._require_dict(
                    raw.get("target_snapshot"), "target_snapshot", context
                ),
                "misfire_policy": MeerkatClient._parse_schedule_misfire_policy(
                    raw.get("misfire_policy"), context
                ),
                "overlap_policy": overlap_policy,
                "missing_target_policy": missing_target_policy,
                "attempt_count": (
                    MeerkatClient._require_non_negative_integer_field(
                        raw, "attempt_count", context
                    )
                ),
                "created_at_utc": MeerkatClient._require_string_field(
                    raw, "created_at_utc", context
                ),
                "claimed_by": MeerkatClient._optional_string_field(
                    raw, "claimed_by", context
                ),
                "lease_expires_at_utc": MeerkatClient._optional_string_field(
                    raw, "lease_expires_at_utc", context
                ),
                "delivery_correlation_id": (
                    MeerkatClient._optional_string_field(
                        raw, "delivery_correlation_id", context
                    )
                ),
                "last_receipt": MeerkatClient._optional_dict_field(
                    raw, "last_receipt", context
                ),
                "failure_class": MeerkatClient._optional_string_field(
                    raw, "failure_class", context
                ),
                "runtime_outcome": MeerkatClient._optional_dict_field(
                    raw, "runtime_outcome", context
                ),
                "failure_detail": MeerkatClient._optional_string_field(
                    raw, "failure_detail", context
                ),
                "claimed_at_utc": MeerkatClient._optional_string_field(
                    raw, "claimed_at_utc", context
                ),
                "dispatched_at_utc": MeerkatClient._optional_string_field(
                    raw, "dispatched_at_utc", context
                ),
                "completed_at_utc": MeerkatClient._optional_string_field(
                    raw, "completed_at_utc", context
                ),
                "superseded_by_revision": superseded_by_revision,
                "superseded_by_occurrence": MeerkatClient._optional_string_field(
                    raw, "superseded_by_occurrence", context
                ),
                "missed_due_times": missed_due_times,
                "condition_not_met": condition_not_met,
            },
        )

    @staticmethod
    def _parse_mob_reporting_members(
        raw: dict[str, Any],
        context: str,
    ) -> list[MobReportingMember]:
        """The ``reporting_members`` rows of a retire or a release answer.
        A host that does not send the field answers no rows."""
        rows = MeerkatClient._require_list_field(raw, "reporting_members", context)
        members: list[MobReportingMember] = []
        for index, row in enumerate(rows):
            row_context = f"{context}: reporting_members[{index}]"
            entry = MeerkatClient._require_dict(row, "row", row_context)
            members.append(
                MobReportingMember(
                    mob_id=MeerkatClient._require_string_field(entry, "mob_id", row_context),
                    agent_identity=MeerkatClient._require_string_field(
                        entry, "agent_identity", row_context
                    ),
                )
            )
        return members

    @staticmethod
    def _parse_mob_grant_record(
        raw: dict[str, Any],
        context: str,
    ) -> MobGrantRecord:
        principal = MeerkatClient._require_string_field(raw, "principal", context)
        scopes_raw = MeerkatClient._require_present_list_field(raw, "scopes", context)
        scopes: list[MobControlScope] = []
        for index, scope in enumerate(scopes_raw):
            if not isinstance(scope, str) or scope not in _MOB_CONTROL_SCOPES:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: scopes[{index}] is outside the control-scope vocabulary",
                )
            scopes.append(cast(MobControlScope, scope))
        expires_at_ms: int | None = None
        if raw.get("expires_at_ms") is not None:
            expires_at_ms = MeerkatClient._require_non_negative_integer_field(
                raw,
                "expires_at_ms",
                context,
            )
        return {
            "principal": principal,
            "scopes": scopes,
            **({"expires_at_ms": expires_at_ms} if expires_at_ms is not None else {}),
        }

    @staticmethod
    def _require_present_field(
        raw: dict[str, Any],
        field: str,
        context: str,
    ) -> Any:
        if field not in raw:
            raise MeerkatError("INVALID_RESPONSE", f"{context}: missing {field}")
        return raw[field]

    @staticmethod
    def _validate_optional_response_string(
        raw: dict[str, Any],
        field: str,
        context: str,
    ) -> None:
        if field in raw and not isinstance(raw[field], str):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: {field} must be a string",
            )

    @staticmethod
    def _validate_nullable_response_string(
        raw: dict[str, Any],
        field: str,
        context: str,
    ) -> None:
        if field in raw and raw[field] is not None and not isinstance(raw[field], str):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: {field} must be a string or null",
            )

    @staticmethod
    def _validate_optional_response_bool(
        raw: dict[str, Any],
        field: str,
        context: str,
    ) -> None:
        if field in raw and not isinstance(raw[field], bool):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: {field} must be boolean",
            )

    @staticmethod
    def _validate_wire_content_block(
        raw: Any,
        context: str,
        *,
        system_notice_content: bool = False,
    ) -> dict[str, Any]:
        block = MeerkatClient._require_dict(raw, "content block", context)
        block_type = MeerkatClient._require_string_field(block, "type", context)
        allowed = (
            {"text", "image", "video", "structured", "skill_context"}
            if system_notice_content
            else {"text", "image", "video", "structured", "unknown"}
        )
        if block_type not in allowed:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported content block type {block_type!r}",
            )

        if block_type == "text":
            MeerkatClient._require_present_string_field(block, "text", context)
        elif block_type == "image":
            MeerkatClient._require_present_string_field(block, "media_type", context)
            source = MeerkatClient._require_string_field(block, "source", context)
            if source == "inline":
                MeerkatClient._require_present_string_field(block, "data", context)
            elif source == "blob":
                MeerkatClient._require_string_field(block, "blob_id", context)
            else:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported image source {source!r}",
                )
        elif block_type == "video":
            MeerkatClient._require_present_string_field(block, "media_type", context)
            MeerkatClient._require_non_negative_integer_field(
                block,
                "duration_ms",
                context,
            )
            source = MeerkatClient._require_string_field(block, "source", context)
            if source == "inline":
                MeerkatClient._require_present_string_field(block, "data", context)
            elif source == "uri":
                MeerkatClient._require_string_field(block, "uri", context)
            else:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported video source {source!r}",
                )
        elif block_type == "structured":
            MeerkatClient._require_present_field(block, "data", context)
        elif block_type == "skill_context":
            skill_key = MeerkatClient._require_dict(
                block.get("skill_key"),
                "skill_key",
                context,
            )
            MeerkatClient._require_string_field(
                skill_key,
                "source_uuid",
                f"{context}: skill_key",
            )
            MeerkatClient._require_string_field(
                skill_key,
                "skill_name",
                f"{context}: skill_key",
            )
            MeerkatClient._require_present_string_field(block, "text", context)
        return block

    @staticmethod
    def _validate_optional_confinement_refusal(raw: dict[str, Any], context: str) -> None:
        if raw.get("confinement_refusal") is None:
            return
        refusal = MeerkatClient._require_string_field(raw, "confinement_refusal", context)
        if refusal not in {
            "invalid_requirement", "invalid_launch", "unsupported_requirement",
            "backend_unavailable", "preparation_failed",
            "untrusted_configuration_source",
        }:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported confinement_refusal {refusal!r}",
            )

    @staticmethod
    def _validate_tool_config_status(raw: Any, context: str) -> None:
        status = MeerkatClient._require_dict(raw, "status_info", context)
        kind = MeerkatClient._require_string_field(status, "kind", context)
        if kind == "boundary_applied":
            MeerkatClient._require_bool_field(status, "base_changed", context)
            MeerkatClient._require_non_negative_integer_field(
                status,
                "revision",
                context,
            )
            MeerkatClient._require_bool_field(status, "visible_changed", context)
        elif kind == "deferred_catalog_delta":
            for field in (
                "added_hidden_count",
                "pending_source_count",
                "removed_hidden_count",
            ):
                MeerkatClient._require_non_negative_integer_field(
                    status,
                    field,
                    context,
                )
        elif kind == "warning_failed_closed":
            MeerkatClient._require_present_string_field(status, "error", context)
        elif kind == "external_tool_delta":
            phase = MeerkatClient._require_string_field(status, "phase", context)
            if phase not in {"pending", "applied", "draining", "forced", "failed"}:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported external-tool phase {phase!r}",
                )
            MeerkatClient._validate_nullable_response_string(status, "detail", context)
            MeerkatClient._validate_optional_confinement_refusal(status, context)
        else:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported tool-config status {kind!r}",
            )

    @staticmethod
    def _validate_tool_config_payload(raw: Any, context: str) -> None:
        payload = MeerkatClient._require_dict(raw, "payload", context)
        operation = MeerkatClient._require_string_field(
            payload,
            "operation",
            context,
        )
        if operation not in {"add", "remove", "reload"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported tool-config operation {operation!r}",
            )
        # rkat-rpc 0.9.3 and earlier wrote the lifecycle bit as `persisted`.
        settled_field = "settled" if "settled" in payload else "persisted"
        MeerkatClient._require_bool_field(payload, settled_field, context)
        MeerkatClient._require_present_string_field(payload, "target", context)
        MeerkatClient._validate_tool_config_status(
            payload.get("status_info"),
            f"{context}: status_info",
        )
        if "applied_at_turn" in payload and payload["applied_at_turn"] is not None:
            MeerkatClient._require_non_negative_integer_field(
                payload,
                "applied_at_turn",
                context,
            )
        if "domain" in payload and payload["domain"] is not None:
            domain = MeerkatClient._require_string_field(payload, "domain", context)
            if domain not in {"tool_scope", "deferred_catalog"}:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported tool-config domain {domain!r}",
                )
        if (
            "deferred_catalog_delta" in payload
            and payload["deferred_catalog_delta"] is not None
        ):
            delta = MeerkatClient._require_dict(
                payload["deferred_catalog_delta"],
                "deferred_catalog_delta",
                context,
            )
            for field in (
                "added_hidden_names",
                "pending_sources",
                "removed_hidden_names",
            ):
                if field in delta:
                    MeerkatClient._parse_nonempty_string_list(
                        delta[field],
                        f"{context}: deferred_catalog_delta.{field}",
                    )

    @staticmethod
    def _validate_system_notice_block(raw: Any, context: str) -> None:
        block = MeerkatClient._require_dict(raw, "system notice block", context)
        block_type = MeerkatClient._require_string_field(block, "type", context)
        if block_type not in _SYSTEM_NOTICE_BLOCK_TYPES:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported system-notice block {block_type!r}",
            )

        def validate_content() -> None:
            if "content" not in block:
                return
            content = MeerkatClient._require_present_list_field(
                block,
                "content",
                context,
            )
            for index, content_block in enumerate(content):
                MeerkatClient._validate_wire_content_block(
                    content_block,
                    f"{context}: content[{index}]",
                    system_notice_content=True,
                )

        if block_type == "comms":
            direction = MeerkatClient._require_string_field(
                block,
                "direction",
                context,
            )
            if direction not in _SYSTEM_NOTICE_DIRECTIONS:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported comms direction {direction!r}",
                )
            MeerkatClient._require_present_string_field(block, "kind", context)
            for field in ("intent", "request_id", "status", "summary"):
                MeerkatClient._validate_nullable_response_string(block, field, context)
            if "peer" in block and block["peer"] is not None:
                peer = MeerkatClient._require_dict(block["peer"], "peer", context)
                MeerkatClient._require_string_field(peer, "id", f"{context}: peer")
                MeerkatClient._validate_nullable_response_string(
                    peer,
                    "display_name",
                    f"{context}: peer",
                )
            if "sender_taint" in block and block["sender_taint"] is not None:
                sender_taint = MeerkatClient._require_string_field(
                    block,
                    "sender_taint",
                    context,
                )
                if sender_taint not in {"clean", "tainted"}:
                    raise MeerkatError(
                        "INVALID_RESPONSE",
                        f"{context}: unsupported sender_taint {sender_taint!r}",
                    )
            validate_content()
        elif block_type == "external_event":
            MeerkatClient._require_present_string_field(block, "event_type", context)
            MeerkatClient._require_present_string_field(block, "source", context)
            MeerkatClient._validate_nullable_response_string(block, "body", context)
            MeerkatClient._validate_nullable_response_string(block, "summary", context)
            validate_content()
        elif block_type == "tool_config":
            MeerkatClient._validate_tool_config_payload(
                block.get("payload"),
                f"{context}: payload",
            )
        elif block_type == "mcp":
            MeerkatClient._validate_optional_confinement_refusal(block, context)
            for field in ("detail", "server_id"):
                MeerkatClient._validate_nullable_response_string(block, field, context)
            if "operation" in block and block["operation"] is not None:
                operation = MeerkatClient._require_string_field(
                    block,
                    "operation",
                    context,
                )
                if operation not in {"add", "remove", "reload"}:
                    raise MeerkatError(
                        "INVALID_RESPONSE",
                        f"{context}: unsupported MCP operation {operation!r}",
                    )
            if "pending_sources" in block:
                MeerkatClient._parse_nonempty_string_list(
                    block["pending_sources"],
                    f"{context}: pending_sources",
                )
            # rkat-rpc 0.9.3 and earlier wrote the lifecycle bit as `persisted`.
            for field in ("settled", "persisted"):
                MeerkatClient._validate_optional_response_bool(block, field, context)
            if "phase" in block and block["phase"] is not None:
                phase = MeerkatClient._require_string_field(block, "phase", context)
                if phase not in {
                    "pending",
                    "applied",
                    "draining",
                    "forced",
                    "failed",
                }:
                    raise MeerkatError(
                        "INVALID_RESPONSE",
                        f"{context}: unsupported MCP phase {phase!r}",
                    )
        elif block_type == "background_job":
            MeerkatClient._require_string_field(block, "job_id", context)
            status = MeerkatClient._require_string_field(block, "status", context)
            if status not in {
                "completed",
                "failed",
                "aborted",
                "cancelled",
                "retired",
                "terminated",
            }:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported background-job status {status!r}",
                )
            MeerkatClient._validate_nullable_response_string(block, "detail", context)
            MeerkatClient._validate_nullable_response_string(
                block,
                "display_name",
                context,
            )
        elif block_type == "auth":
            MeerkatClient._require_present_string_field(block, "state", context)
            MeerkatClient._validate_nullable_response_string(block, "binding", context)
            MeerkatClient._validate_nullable_response_string(block, "detail", context)
        elif block_type == "runtime_notice":
            MeerkatClient._require_present_string_field(block, "category", context)
            MeerkatClient._validate_nullable_response_string(block, "detail", context)
            validate_content()
        elif block_type == "tool_process_interrupted":
            MeerkatClient._require_present_string_field(block, "run_id", context)
            MeerkatClient._validate_nullable_response_string(block, "tool_call_id", context)
            # Core decodes a variant it does not know as unknown, so only the
            # tag is required here: a newer kind is not a malformed row.
            for field in ("spawner", "cessation", "disposition"):
                tagged = MeerkatClient._require_dict(
                    block.get(field), field, f"{context}: {field}"
                )
                MeerkatClient._require_string_field(tagged, "kind", f"{context}: {field}")
        elif block_type == "fork_boundary":
            for field in ("child_session_id", "summary"):
                MeerkatClient._require_present_string_field(block, field, context)
            for field in ("fork", "source_system_prompt"):
                MeerkatClient._require_string_field(block, field, context)
            MeerkatClient._require_dict(block.get("source"), "source", f"{context}: source")
            tools = MeerkatClient._require_dict(block.get("tools"), "tools", f"{context}: tools")
            MeerkatClient._require_string_field(tools, "comparison", f"{context}: tools")
        else:
            MeerkatClient._validate_nullable_response_string(block, "summary", context)

    @staticmethod
    def _validate_wire_provider_meta(raw: Any, context: str) -> None:
        meta = MeerkatClient._require_dict(raw, "meta", context)
        provider = MeerkatClient._require_string_field(meta, "provider", context)
        required_payload = {
            "anthropic": "signature",
            "anthropic_redacted": "data",
            "anthropic_compaction": "content",
            "gemini": "thoughtSignature",
            "open_ai_response": "response_id",
        }.get(provider)
        if required_payload is not None:
            MeerkatClient._require_present_string_field(
                meta,
                required_payload,
                context,
            )
        elif provider == "gemini_function_call":
            MeerkatClient._require_present_string_field(meta, "provider_id", context)
            MeerkatClient._validate_nullable_response_string(meta, "thoughtSignature", context)
        elif provider == "open_ai":
            MeerkatClient._require_present_string_field(meta, "id", context)
            for field in ("encrypted_content", "phase", "response_id"):
                MeerkatClient._validate_nullable_response_string(
                    meta,
                    field,
                    context,
                )
        elif provider == "open_ai_assistant_message":
            MeerkatClient._require_present_string_field(meta, "id", context)
            # The phase is advisory: a phase this SDK does not know is kept
            # as given, never refused.
            for field in ("phase", "response_id"):
                MeerkatClient._validate_nullable_response_string(
                    meta,
                    field,
                    context,
                )
        elif provider != "unknown":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported provider metadata {provider!r}",
            )

    @staticmethod
    def _validate_wire_server_tool_kind(raw: Any, context: str) -> None:
        kind = MeerkatClient._require_dict(raw, "kind", context)
        kind_name = MeerkatClient._require_string_field(kind, "kind", context)
        if kind_name in {"web_search", "google_search"}:
            return
        if kind_name == "provider_native":
            MeerkatClient._require_present_string_field(kind, "name", context)
            return
        if kind_name == "unknown":
            MeerkatClient._require_present_string_field(kind, "debug", context)
            return
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: unsupported server-tool kind {kind_name!r}",
        )

    @staticmethod
    def _validate_blob_ref(raw: Any, context: str) -> None:
        blob_ref = MeerkatClient._require_dict(raw, "blob_ref", context)
        MeerkatClient._require_present_string_field(blob_ref, "blob_id", context)
        MeerkatClient._require_present_string_field(blob_ref, "media_type", context)

    @staticmethod
    def _validate_provider_image_metadata(raw: Any, context: str) -> None:
        meta = MeerkatClient._require_dict(raw, "meta", context)
        provider = MeerkatClient._require_string_field(meta, "provider", context)
        if provider == "not_emitted":
            return
        if provider == "openai":
            MeerkatClient._require_present_string_field(meta, "target_model", context)
            for field in ("response_id", "image_generation_call_id"):
                MeerkatClient._validate_nullable_response_string(
                    meta,
                    field,
                    context,
                )
            return
        if provider == "gemini":
            MeerkatClient._require_present_string_field(meta, "target_model", context)
            for field in ("response_id", "continuity_ref"):
                MeerkatClient._validate_nullable_response_string(
                    meta,
                    field,
                    context,
                )
            return
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: unsupported image metadata provider {provider!r}",
        )

    @staticmethod
    def _validate_revised_prompt_disposition(raw: Any, context: str) -> None:
        revised_prompt = MeerkatClient._require_dict(
            raw,
            "revised_prompt",
            context,
        )
        disposition = MeerkatClient._require_string_field(
            revised_prompt,
            "disposition",
            context,
        )
        if disposition in {"not_requested", "unsupported_by_backend", "unchanged"}:
            return
        if disposition != "revised":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported revised-prompt disposition {disposition!r}",
            )
        source = MeerkatClient._require_string_field(
            revised_prompt,
            "source",
            context,
        )
        if source not in {"provider", "meerkat_projection"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported revised-prompt source {source!r}",
            )
        text = MeerkatClient._require_dict(
            revised_prompt.get("text"),
            "text",
            context,
        )
        MeerkatClient._require_present_string_field(
            text,
            "content",
            f"{context}: text",
        )

    @staticmethod
    def _validate_wire_assistant_block(raw: Any, context: str) -> None:
        block = MeerkatClient._require_dict(raw, "assistant block", context)
        block_type = MeerkatClient._require_string_field(block, "block_type", context)
        if block_type not in {
            "text",
            "transcript",
            "reasoning",
            "tool_use",
            "server_tool_content",
            "image",
            "unknown",
        }:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported assistant block {block_type!r}",
            )
        if block_type == "unknown":
            return

        data = MeerkatClient._require_dict(block.get("data"), "data", context)
        data_context = f"{context}: data"
        if block_type != "image" and "meta" in data and data["meta"] is not None:
            MeerkatClient._validate_wire_provider_meta(
                data["meta"],
                f"{data_context}: meta",
            )
        if block_type == "text":
            MeerkatClient._require_present_string_field(data, "text", data_context)
        elif block_type == "transcript":
            MeerkatClient._require_present_string_field(data, "text", data_context)
            source = MeerkatClient._require_dict(
                data.get("source"),
                "source",
                data_context,
            )
            source_kind = MeerkatClient._require_string_field(
                source,
                "kind",
                f"{data_context}: source",
            )
            if source_kind == "unknown":
                MeerkatClient._require_present_string_field(
                    source,
                    "debug",
                    f"{data_context}: source",
                )
            elif source_kind not in _TRANSCRIPT_SOURCE_KINDS:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported transcript source {source_kind!r}",
                )
        elif block_type == "reasoning":
            MeerkatClient._validate_optional_response_string(
                data,
                "text",
                data_context,
            )
        elif block_type == "tool_use":
            MeerkatClient._require_present_field(data, "args", data_context)
            MeerkatClient._require_string_field(data, "id", data_context)
            MeerkatClient._require_string_field(data, "name", data_context)
        elif block_type == "server_tool_content":
            MeerkatClient._require_present_field(data, "content", data_context)
            MeerkatClient._validate_wire_server_tool_kind(
                data.get("kind"),
                f"{data_context}: kind",
            )
            MeerkatClient._validate_nullable_response_string(data, "id", data_context)
        else:
            MeerkatClient._validate_blob_ref(
                data.get("blob_ref"),
                f"{data_context}: blob_ref",
            )
            MeerkatClient._require_non_negative_integer_field(
                data, "height", data_context
            )
            MeerkatClient._require_string_field(data, "image_id", data_context)
            MeerkatClient._require_present_string_field(
                data, "media_type", data_context
            )
            MeerkatClient._validate_provider_image_metadata(
                data.get("meta"),
                f"{data_context}: meta",
            )
            MeerkatClient._validate_revised_prompt_disposition(
                data.get("revised_prompt"),
                f"{data_context}: revised_prompt",
            )
            MeerkatClient._require_non_negative_integer_field(
                data, "width", data_context
            )

    @staticmethod
    def _validate_wire_tool_result(raw: Any, context: str) -> None:
        result = MeerkatClient._require_dict(raw, "tool result", context)
        MeerkatClient._require_string_field(result, "tool_use_id", context)
        content = MeerkatClient._require_present_field(result, "content", context)
        if content is None:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: content must not be null",
            )
        if isinstance(content, list):
            for index, block in enumerate(content):
                MeerkatClient._validate_wire_content_block(
                    block,
                    f"{context}: content[{index}]",
                )
        elif not isinstance(content, str):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: content must be a string or block list",
            )
        MeerkatClient._validate_optional_response_bool(result, "is_error", context)
        MeerkatClient._validate_tool_dispatch_settlement_failures(result, context)

    @staticmethod
    def _validate_tool_dispatch_settlement_failures(
        result: dict[str, Any],
        context: str,
    ) -> None:
        field_domains = {
            "admission_source": ToolDispatchAdmissionSource,
            "effect_kind": LiveBridgeEffectKind,
            "physical_outcome": LiveBridgeEffectOutcome,
            "failure_kind": ToolDispatchTerminalErrorKind,
        }
        for index, raw in enumerate(
            MeerkatClient._require_list_field(result, "settlement_failures", context)
        ):
            item_context = f"{context}: settlement_failures[{index}]"
            record = MeerkatClient._require_dict(raw, "settlement failure", item_context)
            if set(record) - field_domains.keys():
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{item_context}: unknown settlement field",
                )
            for name, literal_type in field_domains.items():
                value = MeerkatClient._require_string_field(record, name, item_context)
                if value not in _literal_values(literal_type):
                    raise MeerkatError(
                        "INVALID_RESPONSE",
                        f"{item_context}: unsupported {name}",
                    )

    @staticmethod
    def _validate_wire_history_row(raw: Any, context: str) -> WireHistoryRow:
        row = MeerkatClient._require_dict(raw, "history row", context)
        role = MeerkatClient._require_string_field(row, "role", context)
        MeerkatClient._require_string_field(row, "created_at", context)
        for field in ("interaction_id", "run_id"):
            value = row.get(field)
            if value is not None and (not isinstance(value, str) or not value):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: {field} must be a non-empty string",
                )

        if role == "system":
            MeerkatClient._require_present_string_field(row, "content", context)
        elif role == "system_notice":
            kind = MeerkatClient._require_string_field(row, "kind", context)
            if kind not in _SYSTEM_NOTICE_KINDS:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported system-notice kind {kind!r}",
                )
            MeerkatClient._validate_nullable_response_string(row, "body", context)
            MeerkatClient._validate_optional_response_string(row, "content", context)
            if "blocks" in row:
                blocks = MeerkatClient._require_present_list_field(
                    row,
                    "blocks",
                    context,
                )
                for index, block in enumerate(blocks):
                    MeerkatClient._validate_system_notice_block(
                        block,
                        f"{context}: blocks[{index}]",
                    )
        elif role == "user":
            content = MeerkatClient._require_present_field(row, "content", context)
            if content is None:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: content must not be null",
                )
            if isinstance(content, list):
                for index, block in enumerate(content):
                    MeerkatClient._validate_wire_content_block(
                        block,
                        f"{context}: content[{index}]",
                    )
            elif not isinstance(content, str):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: content must be a string or block list",
                )
            transcript_role = None
            if row.get("transcript_role") is not None:
                transcript_role = MeerkatClient._require_string_field(
                    row, "transcript_role", context
                )
            if transcript_role is not None and transcript_role not in _TRANSCRIPT_USER_ROLES:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported transcript_role {transcript_role!r}",
                )
        elif role == "block_assistant":
            MeerkatClient._validate_nullable_response_string(
                row, "assistant_message_id", context
            )
            MeerkatClient._parse_realtime_message_origin(
                row.get("realtime_origin"), f"{context}: realtime_origin"
            )
            blocks = MeerkatClient._require_present_list_field(
                row,
                "blocks",
                context,
            )
            for index, block in enumerate(blocks):
                MeerkatClient._validate_wire_assistant_block(
                    block,
                    f"{context}: blocks[{index}]",
                )
            # A nonterminal snapshot (a voice turn still speaking) carries no
            # stop reason; the wire type has it optional.
            stop_reason = None
            if row.get("stop_reason") is not None:
                stop_reason = MeerkatClient._require_string_field(
                    row, "stop_reason", context
                )
            if stop_reason is not None and stop_reason not in _WIRE_STOP_REASONS:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported stop_reason {stop_reason!r}",
                )
        elif role == "tool_results":
            results = MeerkatClient._require_present_list_field(
                row,
                "results",
                context,
            )
            for index, result in enumerate(results):
                MeerkatClient._validate_wire_tool_result(
                    result,
                    f"{context}: results[{index}]",
                )
        else:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported role {role!r}",
            )
        return cast(WireHistoryRow, row)

    @staticmethod
    def _parse_mob_member_history_result(
        raw: Any,
    ) -> MobMemberHistoryResult:
        context = "Invalid mob/member_history response"
        result = MeerkatClient._require_dict(raw, "result", context)
        page_raw = MeerkatClient._require_dict(result.get("page"), "page", context)
        messages_raw = MeerkatClient._require_present_list_field(
            page_raw,
            "messages",
            f"{context}: page",
        )
        messages = [
            MeerkatClient._validate_wire_history_row(
                row,
                f"{context}: page.messages[{index}]",
            )
            for index, row in enumerate(messages_raw)
        ]
        from_index = MeerkatClient._require_non_negative_integer_field(
            page_raw,
            "from_index",
            f"{context}: page",
        )
        message_count = MeerkatClient._require_non_negative_integer_field(
            page_raw,
            "message_count",
            f"{context}: page",
        )
        complete = MeerkatClient._require_bool_field(
            page_raw,
            "complete",
            f"{context}: page",
        )
        next_index: int | None = None
        if page_raw.get("next_index") is not None:
            next_index = MeerkatClient._require_non_negative_integer_field(
                page_raw,
                "next_index",
                f"{context}: page",
            )
        page_end = from_index + len(messages)
        if page_end > message_count:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: page ends beyond message_count",
            )
        if complete != (page_end == message_count):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: complete must match whether the page reaches message_count",
            )
        if complete and next_index is not None:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: complete page must not carry next_index",
            )
        if not complete:
            if not messages:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: incomplete page must make progress",
                )
            if next_index != page_end:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: incomplete page next_index must equal served end",
                )
        provenance = MeerkatClient._require_string_field(
            result,
            "provenance",
            context,
        )
        if provenance not in {"host_claimed", "controlling_host_verified"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported provenance {provenance!r}",
            )
        placement = MeerkatClient._optional_string_field(
            result,
            "placement",
            context,
        )
        if placement == "":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: placement must be non-empty",
            )
        page = WireMemberHistoryPageBody(
            complete=complete,
            from_index=from_index,
            message_count=message_count,
            messages=messages,
            next_index=next_index,
        )
        return MobMemberHistoryResult(
            generation=MeerkatClient._require_non_negative_integer_field(
                result,
                "generation",
                context,
            ),
            page=page,
            provenance=cast(WireProjectionProvenance, provenance),
            placement=placement,
        )

    @staticmethod
    def _parse_mob_host_capabilities(
        raw: Any,
        context: str,
    ) -> WireHostCapabilityFlags:
        capabilities = MeerkatClient._require_dict(raw, "capabilities", context)
        protocol_min = MeerkatClient._require_non_negative_integer_field(
            capabilities,
            "protocol_min",
            context,
        )
        protocol_max = MeerkatClient._require_non_negative_integer_field(
            capabilities,
            "protocol_max",
            context,
        )
        if protocol_min > protocol_max:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: protocol_min exceeds protocol_max",
            )
        live_endpoint = MeerkatClient._optional_string_field(
            capabilities,
            "live_endpoint",
            context,
        )
        if live_endpoint == "":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: live_endpoint must be non-empty",
            )
        resolvable_providers: list[str] | None = None
        if "resolvable_providers" in capabilities:
            resolvable_providers = MeerkatClient._parse_nonempty_string_list(
                capabilities["resolvable_providers"],
                f"{context}: resolvable_providers",
            )
        tracked_input_cancel = False
        if "tracked_input_cancel" in capabilities:
            tracked_input_cancel = MeerkatClient._require_bool_field(
                capabilities,
                "tracked_input_cancel",
                context,
            )
        # A host that declared nothing leaves the member out.
        member_work_orders = False
        if "member_work_orders" in capabilities:
            member_work_orders = MeerkatClient._require_bool_field(
                capabilities,
                "member_work_orders",
                context,
            )
        return WireHostCapabilityFlags(
            approval_forwarding=MeerkatClient._require_bool_field(
                capabilities,
                "approval_forwarding",
                context,
            ),
            autonomous_members=MeerkatClient._require_bool_field(
                capabilities,
                "autonomous_members",
                context,
            ),
            durable_sessions=MeerkatClient._require_bool_field(
                capabilities,
                "durable_sessions",
                context,
            ),
            engine_version=MeerkatClient._require_string_field(
                capabilities,
                "engine_version",
                context,
            ),
            hard_cancel_member=MeerkatClient._require_bool_field(
                capabilities,
                "hard_cancel_member",
                context,
            ),
            mcp=MeerkatClient._require_bool_field(capabilities, "mcp", context),
            memory_store=MeerkatClient._require_bool_field(
                capabilities,
                "memory_store",
                context,
            ),
            protocol_max=protocol_max,
            protocol_min=protocol_min,
            live_endpoint=live_endpoint,
            member_work_orders=member_work_orders,
            resolvable_providers=resolvable_providers,
            tracked_input_cancel=tracked_input_cancel,
        )

    @staticmethod
    def _parse_mob_host_status(raw: Any, context: str) -> MobHostStatus:
        host = MeerkatClient._require_dict(raw, "host", context)
        bind_phase = MeerkatClient._require_string_field(
            host,
            "bind_phase",
            context,
        )
        if bind_phase not in {"requested", "bound"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported bind_phase {bind_phase!r}",
            )
        authority_epoch: int | None = None
        if host.get("authority_epoch") is not None:
            authority_epoch = MeerkatClient._require_non_negative_integer_field(
                host,
                "authority_epoch",
                context,
            )
        endpoint = MeerkatClient._optional_string_field(host, "endpoint", context)
        if endpoint == "":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: endpoint must be non-empty",
            )
        capabilities = (
            MeerkatClient._parse_mob_host_capabilities(
                host.get("capabilities"),
                f"{context}: capabilities",
            )
            if host.get("capabilities") is not None
            else None
        )
        if bind_phase == "bound" and (
            authority_epoch is None or endpoint is None or capabilities is None
        ):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: bound host missing committed authority facts",
            )
        if bind_phase == "requested" and (
            authority_epoch is not None
            or endpoint is not None
            or capabilities is not None
        ):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: requested host must not claim committed authority facts",
            )
        control_reachability = MeerkatClient._optional_string_field(
            host,
            "control_reachability",
            context,
        )
        if control_reachability is not None and control_reachability not in {
            "reachable",
            "stale",
            "unreachable",
            "unknown",
        }:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported control_reachability",
            )
        last_seen_ms: int | None = None
        if host.get("last_seen_ms") is not None:
            last_seen_ms = MeerkatClient._require_non_negative_integer_field(
                host,
                "last_seen_ms",
                context,
            )
        return MobHostStatus(
            bind_phase=cast(WireHostBindPhase, bind_phase),
            host_id=MeerkatClient._require_string_field(host, "host_id", context),
            materialized_member_count=MeerkatClient._require_non_negative_integer_field(
                host,
                "materialized_member_count",
                context,
            ),
            authority_epoch=authority_epoch,
            capabilities=capabilities,
            control_reachability=cast(WireReachability, control_reachability),
            endpoint=endpoint,
            freshness_reason=MeerkatClient._optional_string_field(
                host,
                "freshness_reason",
                context,
            ),
            last_seen_ms=last_seen_ms,
        )

    @staticmethod
    def _parse_route_install_obligation(
        raw: Any,
        context: str,
    ) -> WireRouteInstallObligation:
        obligation = MeerkatClient._require_dict(raw, "obligation", context)
        return WireRouteInstallObligation(
            edge_a=MeerkatClient._require_string_field(
                obligation,
                "edge_a",
                context,
            ),
            edge_b=MeerkatClient._require_string_field(
                obligation,
                "edge_b",
                context,
            ),
            host=MeerkatClient._require_string_field(obligation, "host", context),
        )

    @staticmethod
    def _parse_external_route_install_obligation(
        raw: Any,
        context: str,
    ) -> WireExternalRouteInstallObligation:
        obligation = MeerkatClient._require_dict(raw, "obligation", context)
        return WireExternalRouteInstallObligation(
            local=MeerkatClient._require_string_field(obligation, "local", context),
            peer_id=MeerkatClient._require_string_field(obligation, "peer_id", context),
            peer_name=MeerkatClient._require_string_field(obligation, "peer_name", context),
            host=MeerkatClient._require_string_field(obligation, "host", context),
        )

    @staticmethod
    def _parse_live_channel_capabilities(
        raw: Any,
        context: str,
    ) -> WireLiveChannelCapabilities:
        capabilities = MeerkatClient._require_dict(raw, "capabilities", context)
        return WireLiveChannelCapabilities(
            audio_in=MeerkatClient._require_bool_field(
                capabilities,
                "audio_in",
                context,
            ),
            audio_out=MeerkatClient._require_bool_field(
                capabilities,
                "audio_out",
                context,
            ),
            barge_in_supported=MeerkatClient._require_bool_field(
                capabilities,
                "barge_in_supported",
                context,
            ),
            image_in=MeerkatClient._require_bool_field(
                capabilities,
                "image_in",
                context,
            ),
            provider_native_resume=MeerkatClient._require_bool_field(
                capabilities,
                "provider_native_resume",
                context,
            ),
            text_in=MeerkatClient._require_bool_field(
                capabilities,
                "text_in",
                context,
            ),
            text_out=MeerkatClient._require_bool_field(
                capabilities,
                "text_out",
                context,
            ),
            transcript_supported=MeerkatClient._require_bool_field(
                capabilities,
                "transcript_supported",
                context,
            ),
            video_in=MeerkatClient._require_bool_field(
                capabilities,
                "video_in",
                context,
            ),
        )

    @staticmethod
    def _parse_live_transport_bootstrap(raw: Any, context: str) -> dict[str, Any]:
        transport = MeerkatClient._require_dict(raw, "transport", context)
        kind = MeerkatClient._require_string_field(
            transport,
            "transport",
            context,
        )
        if kind == "websocket":
            MeerkatClient._require_string_field(transport, "url", context)
            MeerkatClient._require_string_field(transport, "token", context)
        elif kind == "webrtc":
            MeerkatClient._require_string_field(transport, "answer_method", context)
            MeerkatClient._require_string_field(transport, "token", context)
            http_url = MeerkatClient._optional_string_field(
                transport,
                "http_url",
                context,
            )
            if http_url == "":
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: http_url must be non-empty",
                )
        elif kind == "unknown":
            MeerkatClient._require_string_field(transport, "debug", context)
        else:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported transport {kind!r}",
            )
        return transport

    @staticmethod
    def _parse_live_continuity(raw: Any, context: str) -> dict[str, Any]:
        continuity = MeerkatClient._require_dict(raw, "continuity", context)
        mode = MeerkatClient._require_string_field(continuity, "mode", context)
        if mode == "provider_native_resume":
            MeerkatClient._require_string_field(
                continuity,
                "provider_session_id",
                context,
            )
        elif mode == "unknown":
            MeerkatClient._require_string_field(continuity, "debug", context)
        elif mode not in {"fresh", "transcript_only", "degraded"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported continuity mode {mode!r}",
            )
        return continuity

    @staticmethod
    def _parse_live_open_advisories(
        result: dict[str, Any], context: str
    ) -> list[WireLiveOpenAdvisory]:
        """Return what a successful open went ahead without.

        The server omits the field when there is nothing to report, read as
        ``[]``. The vocabulary may grow: an advisory this SDK does not know is
        kept as the string the server sent, so a newer server never fails the
        open. A field that is not a list of non-empty strings is malformed and
        fails closed.
        """
        return list(
            MeerkatClient._parse_nonempty_string_list(
                MeerkatClient._require_list_field(result, "advisories", context),
                f"{context}: advisories",
            )
        )

    @staticmethod
    def _parse_live_open_result(raw: Any, context: str) -> LiveOpenResult:
        result = MeerkatClient._require_dict(raw, "result", context)
        return LiveOpenResult(
            advisories=MeerkatClient._parse_live_open_advisories(result, context),
            capabilities=MeerkatClient._parse_live_channel_capabilities(
                result.get("capabilities"),
                f"{context}: capabilities",
            ),
            channel_id=MeerkatClient._require_string_field(
                result,
                "channel_id",
                context,
            ),
            continuity=cast(
                Any,
                MeerkatClient._parse_live_continuity(
                    result.get("continuity"),
                    f"{context}: continuity",
                ),
            ),
            transport=cast(
                Any,
                MeerkatClient._parse_live_transport_bootstrap(
                    result.get("transport"),
                    f"{context}: transport",
                ),
            ),
        )

    @staticmethod
    def _parse_live_adapter_status(raw: Any, context: str) -> dict[str, Any]:
        status = MeerkatClient._require_dict(raw, "status", context)
        state = MeerkatClient._require_string_field(status, "status", context)
        if state == "degraded":
            reason = MeerkatClient._require_dict(
                status.get("reason"),
                "reason",
                context,
            )
            reason_kind = MeerkatClient._require_string_field(
                reason,
                "kind",
                f"{context}: reason",
            )
            if reason_kind not in {
                "rate_limited",
                "provider_throttled",
                "network_unstable",
                "other",
                "unknown",
            }:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: unsupported degradation reason {reason_kind!r}",
                )
            if reason_kind == "other":
                MeerkatClient._require_present_string_field(
                    reason,
                    "detail",
                    f"{context}: reason",
                )
            elif reason_kind == "unknown":
                MeerkatClient._require_present_string_field(
                    reason,
                    "debug",
                    f"{context}: reason",
                )
        elif state == "unknown":
            MeerkatClient._require_string_field(status, "debug", context)
        elif state not in {"idle", "opening", "ready", "closing", "closed"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported live status {state!r}",
            )
        return status

    @staticmethod
    def _parse_live_status_result(raw: Any, context: str) -> LiveStatusResult:
        result = MeerkatClient._require_dict(raw, "result", context)
        return LiveStatusResult(
            channel_id=MeerkatClient._require_string_field(
                result,
                "channel_id",
                context,
            ),
            status=cast(
                Any,
                MeerkatClient._parse_live_adapter_status(
                    result.get("status"),
                    f"{context}: status",
                ),
            ),
            provider_input_latency=MeerkatClient._parse_live_provider_input_latency(
                result.get("provider_input_latency"),
                f"{context}: provider_input_latency",
            ),
        )

    @staticmethod
    def _parse_live_provider_input_latency(
        raw: Any, context: str
    ) -> WireLiveProviderInputLatency | None:
        """Optional provider input latency telemetry on `live/status`.

        A measurement beside the machine-owned status, never a status itself.
        """
        if raw is None:
            return None
        value = MeerkatClient._require_dict(raw, "provider_input_latency", context)

        def _millis(container: dict[str, Any], field: str) -> int:
            number = container.get(field)
            if not isinstance(number, int) or isinstance(number, bool) or number < 0:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: {field} must be a non-negative integer",
                )
            return number

        latest_raw = value.get("latest")
        latest = None
        if latest_raw is not None:
            reading = MeerkatClient._require_dict(latest_raw, "latest", context)
            latest = WireLiveProviderInputLatencyReading(
                backlog_ms=_millis(reading, "backlog_ms"),
                measured_at_reflected_clock_ms=_millis(
                    reading, "measured_at_reflected_clock_ms"
                ),
            )
        return WireLiveProviderInputLatency(
            reflected_input_clock_ms=_millis(value, "reflected_input_clock_ms"),
            latest=latest,
        )

    @staticmethod
    def _parse_bridge_live_control_outcome(
        raw: Any,
        context: str,
        expected_verb: str,
    ) -> BridgeLiveControlOutcome:
        outcome = MeerkatClient._require_dict(raw, "result", context)
        verb = MeerkatClient._require_string_field(outcome, "verb", context)
        status = MeerkatClient._require_string_field(outcome, "status", context)
        expected_status = {
            "commit_input": "committed",
            "interrupt": "interrupted",
            "truncate": "truncated",
            "refresh": "queued",
        }.get(verb)
        if (
            expected_status is None
            or status != expected_status
            or verb != expected_verb
        ):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: mismatched verb/status outcome",
            )
        return cast(BridgeLiveControlOutcome, outcome)

    @staticmethod
    def _parse_nonempty_string_list(raw: Any, context: str) -> list[str]:
        if not isinstance(raw, list):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context} must be a list",
            )
        parsed: list[str] = []
        for index, value in enumerate(raw):
            if not isinstance(value, str) or not value:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}[{index}] must be a non-empty string",
                )
            parsed.append(value)
        return parsed

    @staticmethod
    def _parse_job_health_coverage(raw: Any, context: str) -> JobHealthCoverage:
        """Parse census coverage.

        An unknown tag is refused rather than defaulted to ``complete``:
        substituting "the census read everything" for a variant this client
        does not understand would relabel an admitted non-answer as a clean
        reading, which is the exact defect the field was added to close.
        """
        value = MeerkatClient._require_dict(raw, "coverage", context)
        kind = MeerkatClient._require_string_field(value, "kind", context)
        if kind == "complete":
            return {"kind": "complete"}
        if kind == "truncated":
            return {
                "kind": "truncated",
                "scanned": MeerkatClient._require_non_negative_integer_field(
                    value, "scanned", context
                ),
                "limit": MeerkatClient._require_non_negative_integer_field(
                    value, "limit", context
                ),
            }
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: unsupported coverage.kind {kind!r}",
        )

    @staticmethod
    def _parse_realtime_message_origin(
        raw: Any, context: str
    ) -> RealtimeMessageOrigin | None:
        """Validate an optional ``realtime_origin`` in its generated wire shape."""
        if raw is None:
            return None
        origin = MeerkatClient._require_dict(raw, "realtime_origin", context)
        MeerkatClient._require_non_negative_integer_field(
            origin, "canonical_row_sequence", context
        )
        MeerkatClient._require_string_field(origin, "channel_id", context)
        MeerkatClient._require_string_field(origin, "session_id", context)
        if "provider_item_ids" in origin:
            items = origin["provider_item_ids"]
            if not isinstance(items, list) or any(
                not isinstance(item, str) for item in items
            ):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: provider_item_ids must be a list of strings",
                )
        observation = origin.get("context_observation_id")
        if observation is not None:
            observation = MeerkatClient._require_dict(
                observation, "context_observation_id", context
            )
            for name in ("channel_id", "namespace", "nonce"):
                MeerkatClient._require_string_field(
                    observation, name, f"{context}: context_observation_id"
                )
        return cast(RealtimeMessageOrigin, origin)

    @staticmethod
    def _require_dict(raw: Any, field: str, context: str) -> dict[str, Any]:
        if not isinstance(raw, dict):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: missing {field}")
        return raw

    @staticmethod
    def _parse_bounded_helper_result(
        raw: Any,
        context: str,
    ) -> MobBoundedHelperResult:
        value = MeerkatClient._require_dict(raw, "bounded_result", context)
        label = MeerkatClient._require_string_field(value, "label", context)
        status = MeerkatClient._require_string_field(value, "status", context)
        text = MeerkatClient._require_present_string_field(value, "text", context)
        allowed = {
            "completed",
            "completed_truncated",
            "failed",
            "failed_truncated",
            "in_progress",
            "in_progress_truncated",
            "unavailable",
            "unavailable_truncated",
        }
        if status not in allowed:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported bounded_result status {status!r}",
            )
        return cast(
            MobBoundedHelperResult,
            {"label": label, "status": status, "text": text},
        )

    @staticmethod
    def _parse_mob_helper_result(
        result: dict[str, Any],
        context: str,
    ) -> MobHelperResult:
        output = MeerkatClient._require_present_string_field(result, "output", context)
        tokens_used = MeerkatClient._require_non_negative_integer_field(
            result, "tokens_used", context
        )
        agent_identity = MeerkatClient._require_string_field(
            result, "agent_identity", context
        )
        member_ref = MeerkatClient._require_string_field(result, "member_ref", context)
        bounded_result = MeerkatClient._parse_bounded_helper_result(
            result.get("bounded_result"), context
        )
        session_id = MeerkatClient._require_string_field(result, "session_id", context)
        usage_raw = MeerkatClient._require_dict(result.get("usage"), "usage", context)
        usage = Usage(
            input_tokens=MeerkatClient._require_non_negative_integer_field(
                usage_raw,
                "input_tokens",
                context,
                "usage.input_tokens",
            ),
            output_tokens=MeerkatClient._require_non_negative_integer_field(
                usage_raw,
                "output_tokens",
                context,
                "usage.output_tokens",
            ),
            cache_creation_tokens=(
                MeerkatClient._require_non_negative_integer_field(
                    usage_raw,
                    "cache_creation_tokens",
                    context,
                    "usage.cache_creation_tokens",
                )
                if usage_raw.get("cache_creation_tokens") is not None
                else None
            ),
            cache_read_tokens=(
                MeerkatClient._require_non_negative_integer_field(
                    usage_raw,
                    "cache_read_tokens",
                    context,
                    "usage.cache_read_tokens",
                )
                if usage_raw.get("cache_read_tokens") is not None
                else None
            ),
        )
        retirement_error: str | None = None
        if result.get("retirement_error") is not None:
            retirement_error = MeerkatClient._require_present_string_field(
                result, "retirement_error", context
            )
        return cast(
            MobHelperResult,
            {
                "output": output,
                "tokens_used": tokens_used,
                "agent_identity": agent_identity,
                "member_ref": member_ref,
                "bounded_result": bounded_result,
                "session_id": session_id,
                "usage": usage,
                "turns": MeerkatClient._require_non_negative_integer_field(
                    result, "turns", context
                ),
                "tool_calls": MeerkatClient._require_non_negative_integer_field(
                    result, "tool_calls", context
                ),
                **(
                    {"retirement_error": retirement_error}
                    if retirement_error is not None
                    else {}
                ),
            },
        )

    @staticmethod
    def _require_string_field(raw: dict[str, Any], field: str, context: str) -> str:
        value = raw.get(field)
        if not isinstance(value, str) or not value:
            raise MeerkatError("INVALID_RESPONSE", f"{context}: missing {field}")
        return value

    @staticmethod
    def _require_present_string_field(
        raw: dict[str, Any], field: str, context: str
    ) -> str:
        value = raw.get(field)
        if not isinstance(value, str):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: missing {field}")
        return value

    @staticmethod
    def _require_number_field(
        raw: dict[str, Any],
        field: str,
        context: str,
        display_field: str | None = None,
    ) -> int | float:
        if field not in raw:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: missing {display_field or field}",
            )
        value = raw.get(field)
        if not isinstance(value, (int, float)) or isinstance(value, bool):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: {display_field or field} must be number",
            )
        return value

    @staticmethod
    def _require_non_negative_integer_field(
        raw: dict[str, Any],
        field: str,
        context: str,
        display_field: str | None = None,
    ) -> int:
        """Return a required wire count/total field (Rust ``usize``/``u64``).

        Delegates the base number check to ``_require_number_field``; a
        present value that is fractional or negative can never be a valid
        unsigned integer, so it is a contract violation and raises
        ``INVALID_RESPONSE`` rather than being accepted as an
        any-finite-number. Mirrors the web SDK
        ``requireNonNegativeIntegerField`` and the TypeScript SDK
        ``requireNonNegativeIntegerField``.
        """
        value = MeerkatClient._require_number_field(raw, field, context, display_field)
        if value < 0 or (isinstance(value, float) and not value.is_integer()):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: {display_field or field} must be a non-negative integer",
            )
        return int(value)

    @staticmethod
    def _require_bool_field(raw: dict[str, Any], field: str, context: str) -> bool:
        value = raw.get(field)
        if not isinstance(value, bool):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: {field} must be boolean"
            )
        return value

    @staticmethod
    def _require_peer_delivery_outcome(raw: dict[str, Any], context: str) -> None:
        """Validate ``delivery`` on a peer ``comms/send`` receipt.

        Accepts exactly one ``PeerDeliveryOutcome`` form: a unit variant name
        or ``{"durably_resolved": {"outcome": <terminal outcome>}}``. Mirrors
        the TypeScript SDK ``requirePeerDeliveryOutcome``.
        """
        if "delivery" not in raw:
            raise MeerkatError("INVALID_RESPONSE", f"{context}: missing delivery")
        delivery = raw["delivery"]
        if isinstance(delivery, str):
            if delivery not in _PEER_DELIVERY_UNIT_OUTCOMES:
                raise MeerkatError("INVALID_RESPONSE", f"{context}: invalid delivery")
            return
        if not isinstance(delivery, dict) or set(delivery) != {"durably_resolved"}:
            raise MeerkatError("INVALID_RESPONSE", f"{context}: invalid delivery")
        resolved = delivery["durably_resolved"]
        if not isinstance(resolved, dict):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid delivery.durably_resolved"
            )
        unknown = set(resolved) - {"outcome"}
        if unknown:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unknown field delivery.durably_resolved."
                f"{sorted(unknown)[0]}",
            )
        outcome = resolved.get("outcome")
        if not isinstance(outcome, str) or outcome not in _PEER_INGRESS_TERMINAL_OUTCOMES:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: invalid delivery.durably_resolved.outcome",
            )

    @staticmethod
    def _parse_comms_send_result(raw: Any) -> CommsSendResult:
        context = "Invalid comms/send response"
        result = MeerkatClient._require_dict(raw, "result", context)
        kind = MeerkatClient._require_string_field(result, "kind", context)

        if kind == "input_accepted":
            allowed = {"kind", "interaction_id", "stream_reserved"}
            MeerkatClient._require_string_field(result, "interaction_id", context)
            MeerkatClient._require_bool_field(result, "stream_reserved", context)
        elif kind in {"peer_message_sent", "peer_lifecycle_sent"}:
            allowed = {"kind", "envelope_id", "delivery"}
            MeerkatClient._require_string_field(result, "envelope_id", context)
            MeerkatClient._require_peer_delivery_outcome(result, context)
        elif kind == "peer_request_sent":
            allowed = {
                "kind",
                "envelope_id",
                "interaction_id",
                "request_id",
                "stream_reserved",
                "delivery",
            }
            MeerkatClient._require_string_field(result, "envelope_id", context)
            MeerkatClient._require_string_field(result, "interaction_id", context)
            MeerkatClient._require_string_field(result, "request_id", context)
            MeerkatClient._require_bool_field(result, "stream_reserved", context)
            MeerkatClient._require_peer_delivery_outcome(result, context)
        elif kind == "peer_response_sent":
            allowed = {"kind", "envelope_id", "in_reply_to", "delivery"}
            MeerkatClient._require_string_field(result, "envelope_id", context)
            MeerkatClient._require_string_field(result, "in_reply_to", context)
            MeerkatClient._require_peer_delivery_outcome(result, context)
        else:
            raise MeerkatError("INVALID_RESPONSE", f"{context}: invalid kind")
        unknown = set(result) - allowed
        if unknown:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unknown field {sorted(unknown)[0]}",
            )
        return cast(CommsSendResult, result)

    @staticmethod
    def _parse_comms_peers_result(raw: Any) -> dict[str, Any]:
        context = "Invalid comms/peers response"
        result = MeerkatClient._require_dict(raw, "result", context)
        MeerkatClient._require_present_list_field(result, "peers", context)
        return result

    @staticmethod
    def _parse_member_progress_snapshot(
        raw: Any, context: str
    ) -> WireMemberProgressSnapshot:
        progress = MeerkatClient._require_dict(raw, "progress", context)
        run_state = MeerkatClient._require_string_field(progress, "run_state", context)
        if run_state not in {"idle", "run_open", "unknown"}:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid progress.run_state"
            )
        last_event = MeerkatClient._require_string_field(
            progress, "last_progress_event", context
        )
        if last_event not in {"execution_advanced", "became_idle", "unchanged"}:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid progress.last_progress_event"
            )
        health = MeerkatClient._require_string_field(progress, "health", context)
        if health not in {"healthy", "degraded", "wedged", "unknown"}:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid progress.health"
            )
        MeerkatClient._require_non_negative_integer_field(
            progress, "in_flight_work", context, "progress.in_flight_work"
        )
        MeerkatClient._require_non_negative_integer_field(
            progress, "last_progress_at_ms", context, "progress.last_progress_at_ms"
        )
        allowed = {
            "run_state",
            "in_flight_work",
            "last_progress_at_ms",
            "last_progress_event",
            "health",
        }
        unknown = set(progress) - allowed
        if unknown:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unknown progress field {sorted(unknown)[0]}",
            )
        return cast(WireMemberProgressSnapshot, progress)

    @staticmethod
    def _parse_member_preview_unavailable(
        raw: dict[str, Any], context: str
    ) -> WireMemberPreviewUnavailable | MobMemberPreviewUnavailableUnknown | None:
        """Return the typed reason a status read carries no observed preview.

        Absent or ``null`` means ``output_preview``/``tokens_used`` are
        observations. The field is advisory and its vocabulary may grow: a
        reason this SDK does not know is read as ``{"unknown": <the value>}``,
        so a newer server never fails the read. A value that is not a string
        is malformed and fails closed.
        """
        value = raw.get("preview_unavailable")
        if value is None:
            return None
        if not isinstance(value, str):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid preview_unavailable"
            )
        if value in {
            "observation_deadline",
            "read_failed",
            "session_absent",
            "not_observed_while_retiring",
            "store_refused",
        }:
            return cast(WireMemberPreviewUnavailable, value)
        return {"unknown": value}

    @staticmethod
    def _parse_member_registration_refusal(
        raw: dict[str, Any], context: str
    ) -> WireMemberRegistrationHookCall | None:
        """Return the hook call that refused a restored member's registration.

        Absent or ``null`` means no host refused the member; a value outside
        the closed vocabulary fails closed.
        """
        value = raw.get("registration_refusal")
        if value is None:
            return None
        if not isinstance(value, str) or value not in {
            "select_destination",
            "select_agent_mandate",
            "prepare_member_surface",
            "verify_member_surface",
        }:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid registration_refusal"
            )
        return cast(WireMemberRegistrationHookCall, value)

    @staticmethod
    def _parse_member_custody_deferral(
        raw: dict[str, Any], context: str
    ) -> MobMemberCustodyDeferral | None:
        """Return the member's custody restore a mob start deferred.

        Absent or ``null`` means no restore is deferred. The field is
        advisory and its vocabularies may grow: a ``restore`` or ``cause``
        this SDK does not know is read as ``{"unknown": <the value>}``, and a
        field it does not know is ignored, so a newer server never fails the
        read. A value that is not an object, or a restore or cause that is
        not a string, is malformed and fails closed.
        """
        value = raw.get("custody_deferred")
        if value is None:
            return None
        if not isinstance(value, dict):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid custody_deferred"
            )
        restore = value.get("restore")
        if not isinstance(restore, str):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid custody_deferred.restore"
            )
        cause = value.get("cause")
        if not isinstance(cause, str):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: invalid custody_deferred.cause"
            )
        return {
            "restore": (
                cast(WireMemberCustodyRestore, restore)
                if restore in {"startup_binding", "cleanup_delivery"}
                else {"unknown": restore}
            ),
            "cause": (
                cast(WireMemberCustodyDeferralCause, cause)
                if cause
                in {
                    "served_elsewhere",
                    "hosting_unavailable",
                    "durable_tail_unprovable",
                    "store_unavailable",
                    "store_unreadable",
                }
                else {"unknown": cause}
            ),
        }

    @staticmethod
    def _optional_string_field(
        raw: dict[str, Any], field: str, context: str
    ) -> str | None:
        """Return an optional wire string, failing closed on malformed shapes.

        An absent or ``null`` field yields ``None``; a field that is
        *present-but-non-string* is a contract violation and raises
        ``INVALID_RESPONSE`` rather than being silently coerced.
        """
        value = raw.get(field)
        if value is None:
            return None
        if not isinstance(value, str):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: {field} must be string")
        return value

    @staticmethod
    def _optional_dict_field(
        raw: dict[str, Any], field: str, context: str
    ) -> dict[str, Any] | None:
        """Return an optional wire object, failing closed on malformed shapes.

        An absent or ``null`` field yields ``None``; a field that is
        *present-but-non-object* is a contract violation and raises
        ``INVALID_RESPONSE`` rather than being silently dropped. Mirrors the
        web SDK ``optionalRecordField`` and the TypeScript SDK
        ``requireRecord``-on-present policy.
        """
        value = raw.get(field)
        if value is None:
            return None
        if not isinstance(value, dict):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: {field} must be object")
        return value

    @staticmethod
    def _optional_number_field(
        raw: dict[str, Any], field: str, context: str
    ) -> int | None:
        """Return an optional wire integer, failing closed on malformed shapes.

        An absent or ``null`` field yields ``None``; a field that is
        *present-but-non-number* (or a bool) is a contract violation and raises
        ``INVALID_RESPONSE`` rather than being silently coerced.
        """
        value = raw.get(field)
        if value is None:
            return None
        if not isinstance(value, (int, float)) or isinstance(value, bool):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: {field} must be number")
        return int(value)

    @staticmethod
    def _optional_non_negative_integer_field(
        raw: dict[str, Any], field: str, context: str
    ) -> int | None:
        """Return an optional unsigned wire integer without coercion.

        Missing and explicit ``null`` both represent ``None`` for optional
        serde fields. Present values must satisfy the same non-negative integer
        contract as required Rust ``usize``/``u64`` fields; booleans,
        fractional numbers, and negative integers are response violations.
        """
        if raw.get(field) is None:
            return None
        return MeerkatClient._require_non_negative_integer_field(
            raw,
            field,
            context,
        )

    @staticmethod
    def _require_list_field(raw: dict[str, Any], field: str, context: str) -> list[Any]:
        """Return a required wire array, failing closed on malformed shapes.

        An absent field is treated as the empty list (the runtime may omit
        empty collections), but a field that is *present-but-non-list* is a
        contract violation and raises ``INVALID_RESPONSE`` rather than being
        silently coerced to ``[]``.
        """
        if field not in raw:
            return []
        value = raw[field]
        if not isinstance(value, list):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: {field} must be a list")
        return value

    @staticmethod
    def _require_present_list_field(
        raw: dict[str, Any], field: str, context: str
    ) -> list[Any]:
        if field not in raw:
            raise MeerkatError("INVALID_RESPONSE", f"{context}: missing {field}")
        return MeerkatClient._require_list_field(raw, field, context)

    @staticmethod
    def _parse_skill_diagnostics(raw: Any) -> SkillRuntimeDiagnostics | None:
        if raw is None:
            return None
        context = "Invalid run result"
        data = MeerkatClient._require_dict(raw, "skill_diagnostics", context)

        source_health_raw = MeerkatClient._require_dict(
            data.get("source_health"),
            "skill_diagnostics.source_health",
            context,
        )
        source_health = SourceHealthSnapshot(
            state=MeerkatClient._require_string_field(
                source_health_raw, "state", context
            ),
            invalid_ratio=MeerkatClient._require_number_field(
                source_health_raw,
                "invalid_ratio",
                context,
                "skill_diagnostics.source_health.invalid_ratio",
            ),
            invalid_count=MeerkatClient._require_non_negative_integer_field(
                source_health_raw,
                "invalid_count",
                context,
                "skill_diagnostics.source_health.invalid_count",
            ),
            total_count=MeerkatClient._require_non_negative_integer_field(
                source_health_raw,
                "total_count",
                context,
                "skill_diagnostics.source_health.total_count",
            ),
            failure_streak=MeerkatClient._require_non_negative_integer_field(
                source_health_raw,
                "failure_streak",
                context,
                "skill_diagnostics.source_health.failure_streak",
            ),
            handshake_failed=MeerkatClient._require_bool_field(
                source_health_raw, "handshake_failed", context
            ),
        )

        quarantined_items: list[SkillQuarantineDiagnostic] = []
        raw_quarantined = MeerkatClient._require_present_list_field(
            data, "quarantined", context
        )
        for idx, item in enumerate(raw_quarantined):
            entry = MeerkatClient._require_dict(
                item,
                f"skill_diagnostics.quarantined[{idx}]",
                context,
            )
            identity = MeerkatClient._require_dict(
                entry.get("identity"),
                f"skill_diagnostics.quarantined[{idx}].identity",
                context,
            )
            quarantined_items.append(
                SkillQuarantineDiagnostic(
                    source_uuid=MeerkatClient._require_string_field(
                        identity, "source_uuid", context
                    ),
                    skill_id=MeerkatClient._require_present_string_field(
                        identity, "raw_id", context
                    ),
                    location=MeerkatClient._require_present_string_field(
                        entry, "location", context
                    ),
                    error_code=MeerkatClient._require_present_string_field(
                        entry, "error_code", context
                    ),
                    error_class=MeerkatClient._require_present_string_field(
                        entry, "error_class", context
                    ),
                    message=MeerkatClient._require_present_string_field(
                        entry, "message", context
                    ),
                    first_seen_unix_secs=MeerkatClient._require_non_negative_integer_field(
                        entry,
                        "first_seen_unix_secs",
                        context,
                        "skill_diagnostics.quarantined.first_seen_unix_secs",
                    ),
                    last_seen_unix_secs=MeerkatClient._require_non_negative_integer_field(
                        entry,
                        "last_seen_unix_secs",
                        context,
                        "skill_diagnostics.quarantined.last_seen_unix_secs",
                    ),
                )
            )

        return SkillRuntimeDiagnostics(
            source_health=source_health,
            quarantined=quarantined_items,
            collection_fault=data.get("collection_fault"),
        )

    @staticmethod
    def _check_version_compatible(server: str, client: str) -> bool:
        # Drive contract-version compatibility off the generated helper
        # (mirrors `ContractVersion::is_compatible_with`) instead of a
        # hand-rolled copy of the rule (dogma row #193).
        return _generated_is_compatible_with(server, client)

    @staticmethod
    def _parse_run_result(data: dict[str, Any]) -> RunResult:
        context = "Invalid run result"
        def parse_usage_field(raw: Any, name: str) -> Usage:
            try:
                return _parse_usage(raw)
            except ValueError as error:
                message = str(error)
                if message.startswith("usage."):
                    message = message[len("usage.") :]
                raise MeerkatError("INVALID_RESPONSE", f"{context}: {name}.{message}") from error

        usage = parse_usage_field(data.get("usage"), "usage")
        run_usage = (
            parse_usage_field(data["run_usage"], "run_usage")
            if data.get("run_usage") is not None
            else None
        )
        request_usage: list[Usage] | None = None
        if data.get("request_usage") is not None:
            rows = MeerkatClient._require_list_field(
                {"request_usage": data["request_usage"]}, "request_usage", context
            )
            request_usage = [
                parse_usage_field(row, f"request_usage[{index}]") for index, row in enumerate(rows)
            ]
        raw_warnings = data.get("schema_warnings")
        schema_warnings: list[SchemaWarning] | None = None
        if raw_warnings is not None:
            warnings = MeerkatClient._require_list_field(
                {"schema_warnings": raw_warnings},
                "schema_warnings",
                context,
            )
            schema_warnings = []
            for idx, warning in enumerate(warnings):
                entry = MeerkatClient._require_dict(
                    warning, f"schema_warnings[{idx}]", context
                )
                schema_warnings.append(
                    SchemaWarning(
                        provider=MeerkatClient._require_present_string_field(
                            entry, "provider", context
                        ),
                        path=MeerkatClient._require_present_string_field(
                            entry, "path", context
                        ),
                        message=MeerkatClient._require_present_string_field(
                            entry, "message", context
                        ),
                    )
                )
        raw_extraction_error = data.get("extraction_error")
        extraction_error = None
        if raw_extraction_error is not None:
            extraction = MeerkatClient._require_dict(
                raw_extraction_error,
                "extraction_error",
                context,
            )
            extraction_error = ExtractionError(
                last_output=MeerkatClient._require_present_string_field(
                    extraction,
                    "last_output",
                    context,
                ),
                attempts=MeerkatClient._require_number_field(
                    extraction,
                    "attempts",
                    context,
                    "extraction_error.attempts",
                ),
                reason=MeerkatClient._require_present_string_field(
                    extraction,
                    "reason",
                    context,
                ),
            )
        return RunResult(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            text=MeerkatClient._require_present_string_field(data, "text", context),
            turns=MeerkatClient._require_number_field(data, "turns", context),
            tool_calls=MeerkatClient._require_number_field(data, "tool_calls", context),
            usage=usage,
            run_usage=run_usage,
            request_usage=request_usage,
            reasoning_effort=parse_reasoning_effort_report(
                data.get("reasoning_effort")
            ),
            terminal_cause_kind=data.get("terminal_cause_kind")
            if isinstance(data.get("terminal_cause_kind"), str)
            else None,
            session_ref=MeerkatClient._optional_string_field(
                data, "session_ref", context
            ),
            structured_output=data.get("structured_output"),
            extraction_error=extraction_error,
            schema_warnings=schema_warnings,
            skill_diagnostics=MeerkatClient._parse_skill_diagnostics(
                data.get("skill_diagnostics")
            ),
            skill_resolution_failures=MeerkatClient._parse_skill_resolution_failures(
                data.get("skill_resolution_failures"), context
            ),
        )

    @staticmethod
    def _parse_skill_resolution_failures(
        raw: Any, context: str
    ) -> list[SkillResolutionFailure] | None:
        """The skills an answer says its session's build left out.

        The answer names them in ``skill_resolution_failures``, beside the
        run result, on a call that did not take the turn's events.  ``None``
        when the answer has no such member: nothing was reported.
        """
        if raw is None:
            return None
        rows = MeerkatClient._require_list_field(
            {"skill_resolution_failures": raw}, "skill_resolution_failures", context
        )
        failures: list[SkillResolutionFailure] = []
        for index, row in enumerate(rows):
            entry = MeerkatClient._require_dict(
                row, f"skill_resolution_failures[{index}]", context
            )
            # The two members of the `skill_resolution_failed` event, read
            # as the event's own parser reads them.
            failures.append(
                SkillResolutionFailure(
                    skill_key=_parse_skill_key(entry.get("skill_key")),
                    reason=_parse_skill_resolution_failure_reason(entry.get("reason")),
                )
            )
        return failures or None

    @staticmethod
    def _parse_session_history(data: Any) -> SessionHistory:
        context = "Invalid session history"
        data = MeerkatClient._require_dict(data, "result", context)
        return SessionHistory(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            session_ref=MeerkatClient._optional_string_field(
                data, "session_ref", context
            ),
            message_count=MeerkatClient._require_non_negative_integer_field(
                data, "message_count", context
            ),
            offset=MeerkatClient._require_non_negative_integer_field(
                data, "offset", context
            ),
            limit=MeerkatClient._optional_non_negative_integer_field(
                data, "limit", context
            ),
            has_more=MeerkatClient._require_bool_field(data, "has_more", context),
            messages=[
                MeerkatClient._parse_session_message(message)
                for message in MeerkatClient._require_present_list_field(
                    data, "messages", context
                )
            ],
        )

    @staticmethod
    def _parse_session_transcript_revision(
        data: Any,
    ) -> SessionTranscriptRevision:
        context = "Invalid session transcript revision"
        data = MeerkatClient._require_dict(data, "result", context)
        return SessionTranscriptRevision(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            session_ref=MeerkatClient._optional_string_field(
                data, "session_ref", context
            ),
            revision=MeerkatClient._require_string_field(data, "revision", context),
            head_revision=MeerkatClient._require_string_field(
                data, "head_revision", context
            ),
            message_count=MeerkatClient._require_non_negative_integer_field(
                data, "message_count", context
            ),
            offset=MeerkatClient._require_non_negative_integer_field(
                data, "offset", context
            ),
            limit=MeerkatClient._optional_non_negative_integer_field(
                data, "limit", context
            ),
            has_more=MeerkatClient._require_bool_field(data, "has_more", context),
            messages=[
                MeerkatClient._parse_session_message(message)
                for message in MeerkatClient._require_present_list_field(
                    data, "messages", context
                )
            ],
        )

    @staticmethod
    def _parse_session_transcript_revision_list(
        data: Any,
    ) -> SessionTranscriptRevisionList:
        context = "Invalid session transcript revision list"
        data = MeerkatClient._require_dict(data, "result", context)
        entries: list[SessionTranscriptRevisionEntry] = []
        for entry in MeerkatClient._require_present_list_field(
            data,
            "entries",
            context,
        ):
            if not isinstance(entry, dict):
                raise MeerkatError(
                    "INVALID_RESPONSE", f"{context}: entries must be objects"
                )
            entries.append(
                SessionTranscriptRevisionEntry(
                    revision=MeerkatClient._require_string_field(
                        entry, "revision", context
                    ),
                    parent_revision=MeerkatClient._require_string_field(
                        entry, "parent_revision", context
                    ),
                    actor=MeerkatClient._optional_string_field(entry, "actor", context),
                    reason=MeerkatClient._require_string_field(
                        entry, "reason", context
                    ),
                    committed_at=MeerkatClient._require_non_negative_integer_field(
                        entry,
                        "committed_at",
                        context,
                    ),
                )
            )
        return SessionTranscriptRevisionList(
            head_revision=MeerkatClient._require_string_field(
                data, "head_revision", context
            ),
            entries=entries,
        )

    @staticmethod
    def _parse_fork_cache_lowered_request_provenance(
        raw: Any,
        context: str,
    ) -> ForkCacheLoweredRequestProvenance:
        data = MeerkatClient._require_dict(
            raw,
            "lowered_request_provenance",
            context,
        )
        provider = MeerkatClient._require_string_field(data, "provider", context)
        if provider not in {"anthropic", "openai", "gemini", "self_hosted", "other"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported provider {provider!r}",
            )
        encoding = MeerkatClient._require_string_field(data, "encoding", context)
        if encoding not in {
            "anthropic_messages_json",
            "open_ai_responses_json",
            "open_ai_chat_completions_json",
            "gemini_generate_content_json",
        }:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported encoding {encoding!r}",
            )
        body_sha256 = data.get("body_sha256")
        if (
            not isinstance(body_sha256, list)
            or len(body_sha256) != 32
            or any(
                not isinstance(byte, int)
                or isinstance(byte, bool)
                or byte < 0
                or byte > 255
                for byte in body_sha256
            )
        ):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: body_sha256 must contain exactly 32 bytes",
            )
        return ForkCacheLoweredRequestProvenance(
            provider=cast(ForkCacheProvider, provider),
            encoding=cast(ForkCacheLoweredRequestEncoding, encoding),
            body_sha256=tuple(body_sha256),
        )

    @staticmethod
    def _parse_fork_authored_cache_breakpoint(
        raw: Any,
        context: str,
    ) -> ForkAuthoredCacheBreakpoint:
        data = MeerkatClient._require_dict(raw, "authored_cache_breakpoint", context)
        provider = MeerkatClient._require_string_field(data, "provider", context)
        if provider not in {"anthropic", "openai", "gemini", "self_hosted", "other"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported provider {provider!r}",
            )
        boundary_data = MeerkatClient._require_dict(
            data.get("boundary"),
            "boundary",
            context,
        )
        boundary_kind = MeerkatClient._require_string_field(
            boundary_data,
            "kind",
            context,
        )
        if boundary_kind not in {"system_profile_prefix", "transcript_after"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported boundary kind {boundary_kind!r}",
            )
        ttl = MeerkatClient._require_string_field(data, "ttl", context)
        # Advisory evidence whose vocabulary grows with provider cache
        # lifetimes: a lifetime this SDK does not know reads as
        # {"unknown": <the value>}, so a newer server never fails the read.
        # A missing, empty or non-string ttl is malformed and fails closed
        # above.
        parsed_ttl: ForkCacheTtl | ForkCacheTtlUnknown = (
            cast(ForkCacheTtl, ttl)
            if ttl
            in {
                "five_minutes",
                "one_hour",
                "thirty_minutes",
                "twenty_four_hours",
                "provider_default",
                "twelve_hours",
            }
            else {"unknown": ttl}
        )
        return ForkAuthoredCacheBreakpoint(
            provider=cast(ForkCacheProvider, provider),
            model=MeerkatClient._require_string_field(data, "model", context),
            boundary=ForkCacheBreakpointBoundary(
                kind=cast(
                    Literal["system_profile_prefix", "transcript_after"],
                    boundary_kind,
                ),
                message_count=MeerkatClient._require_non_negative_integer_field(
                    boundary_data,
                    "message_count",
                    context,
                ),
            ),
            canonical_prefix_sha256=MeerkatClient._require_string_field(
                data,
                "canonical_prefix_sha256",
                context,
            ),
            canonical_prefix_bytes=MeerkatClient._require_non_negative_integer_field(
                data,
                "canonical_prefix_bytes",
                context,
            ),
            rendered_prefix_sha256=MeerkatClient._require_string_field(
                data,
                "rendered_prefix_sha256",
                context,
            ),
            rendered_prefix_bytes=MeerkatClient._require_non_negative_integer_field(
                data,
                "rendered_prefix_bytes",
                context,
            ),
            lowered_request_provenance=(
                MeerkatClient._parse_fork_cache_lowered_request_provenance(
                    data.get("lowered_request_provenance"),
                    context,
                )
            ),
            ttl=parsed_ttl,
        )

    @staticmethod
    def _parse_fork_point(raw: Any, context: str) -> ForkPoint:
        data = MeerkatClient._require_dict(raw, "fork_point", context)
        return ForkPoint(
            message_count=MeerkatClient._require_non_negative_integer_field(
                data,
                "message_count",
                context,
            ),
            authored_cache_breakpoint=(
                MeerkatClient._parse_fork_authored_cache_breakpoint(
                    data.get("authored_cache_breakpoint"),
                    context,
                )
            ),
        )

    @staticmethod
    def _parse_fork_cache_inheritance(raw: Any, context: str) -> ForkCacheInheritance:
        data = MeerkatClient._require_dict(raw, "cache_inheritance", context)
        status = MeerkatClient._require_string_field(data, "status", context)
        if status == "available":
            return ForkCacheInheritanceAvailable(
                fork_point=MeerkatClient._parse_fork_point(
                    data.get("fork_point"),
                    context,
                )
            )
        if status != "unavailable":
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported cache inheritance status {status!r}",
            )
        reason = MeerkatClient._require_string_field(data, "reason", context)
        if reason not in {
            "no_authored_breakpoint_at_boundary",
            "provider_model_mismatch",
            "target_identity_unresolved",
            "target_lowering_unavailable",
            "rendered_prefix_projection_unavailable",
            "authored_evidence_invalid",
        }:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported cache inheritance reason {reason!r}",
            )
        return ForkCacheInheritanceUnavailable(
            message_count=MeerkatClient._require_non_negative_integer_field(
                data,
                "message_count",
                context,
            ),
            reason=cast(ForkCacheInheritanceUnavailableReason, reason),
        )

    @staticmethod
    def _parse_session_fork_result(
        data: RpcSessionForkResult | dict[str, Any],
    ) -> SessionForkResult:
        context = "Invalid session/fork response"
        data = MeerkatClient._require_dict(_wire_value(data), "result", context)
        return SessionForkResult(
            source_session_id=MeerkatClient._require_string_field(
                data, "source_session_id", context
            ),
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            session_ref=MeerkatClient._optional_string_field(
                data,
                "session_ref",
                context,
            ),
            message_count=MeerkatClient._require_non_negative_integer_field(
                data, "message_count", context
            ),
            cache_inheritance=MeerkatClient._parse_fork_cache_inheritance(
                data.get("cache_inheritance"),
                context,
            ),
            reactivated_instruction_count=MeerkatClient._optional_non_negative_integer_field(
                data, "reactivated_instruction_count", context
            )
            or 0,
        )

    @staticmethod
    def _validate_transcript_rewrite_range(raw: Any, context: str) -> None:
        rewrite_range = MeerkatClient._require_dict(raw, "range", context)
        MeerkatClient._require_non_negative_integer_field(
            rewrite_range,
            "start",
            context,
        )
        MeerkatClient._require_non_negative_integer_field(
            rewrite_range,
            "end",
            context,
        )

    @staticmethod
    def _validate_transcript_rewrite_selection(raw: Any, context: str) -> None:
        selection = MeerkatClient._require_dict(raw, "selection", context)
        selection_type = MeerkatClient._require_string_field(
            selection,
            "type",
            context,
        )
        if selection_type == "message_range":
            MeerkatClient._require_non_negative_integer_field(
                selection,
                "start",
                context,
            )
            MeerkatClient._require_non_negative_integer_field(
                selection,
                "end",
                context,
            )
        elif selection_type in {
            "edit_message_range",
            "compaction_message_range",
        }:
            MeerkatClient._validate_transcript_rewrite_range(
                selection.get("range"),
                f"{context}: range",
            )
        else:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported selection type {selection_type!r}",
            )

    @staticmethod
    def _validate_transcript_rewrite_commit(
        raw: Any,
        context: str,
    ) -> dict[str, Any]:
        commit = MeerkatClient._require_dict(raw, "commit", context)
        for field in (
            "parent_revision",
            "revision",
            "original_span_digest",
            "replacement_digest",
        ):
            MeerkatClient._require_string_field(commit, field, context)
        MeerkatClient._validate_nullable_response_string(commit, "actor", context)
        for field in ("messages_before", "messages_after"):
            MeerkatClient._require_non_negative_integer_field(
                commit,
                field,
                context,
            )

        reason = MeerkatClient._require_dict(
            commit.get("reason"),
            "reason",
            context,
        )
        MeerkatClient._require_string_field(reason, "kind", f"{context}: reason")
        MeerkatClient._validate_nullable_response_string(
            reason,
            "note",
            f"{context}: reason",
        )
        MeerkatClient._validate_transcript_rewrite_selection(
            commit.get("selection"),
            f"{context}: selection",
        )

        committed_at = MeerkatClient._require_dict(
            commit.get("committed_at"),
            "committed_at",
            context,
        )
        for field in ("secs_since_epoch", "nanos_since_epoch"):
            MeerkatClient._require_non_negative_integer_field(
                committed_at,
                field,
                f"{context}: committed_at",
            )
        return commit

    @staticmethod
    def _parse_session_transcript_rewrite_result(
        data: Any,
    ) -> SessionTranscriptRewriteResult:
        context = "Invalid session transcript rewrite response"
        data = MeerkatClient._require_dict(data, "result", context)
        commit = MeerkatClient._validate_transcript_rewrite_commit(
            data.get("commit"),
            f"{context}: commit",
        )
        return SessionTranscriptRewriteResult(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            parent_revision=MeerkatClient._require_string_field(
                data, "parent_revision", context
            ),
            revision=MeerkatClient._require_string_field(data, "revision", context),
            message_count=MeerkatClient._require_non_negative_integer_field(
                data,
                "message_count",
                context,
            ),
            commit=dict(commit),
        )

    @staticmethod
    def _parse_system_prompt_update_result(data: Any) -> SystemPromptUpdateResult:
        context = "Invalid system prompt update response"
        data = MeerkatClient._require_dict(data, "result", context)
        version = MeerkatClient._require_non_negative_integer_field(
            data,
            "version",
            context,
        )
        if version == 0:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: version must be greater than zero",
            )
        status = MeerkatClient._require_string_field(data, "status", context)
        if status not in {"applied", "duplicate"}:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: unsupported status {status!r}",
            )
        raw_commit = data.get("commit")
        if status == "applied" and raw_commit is None:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: applied result must carry a commit",
            )
        if status == "duplicate" and raw_commit is not None:
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: duplicate result must not carry a commit",
            )
        commit = None
        if raw_commit is not None:
            commit = dict(
                MeerkatClient._validate_transcript_rewrite_commit(
                    raw_commit,
                    f"{context}: commit",
                )
            )
        return SystemPromptUpdateResult(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            key=MeerkatClient._require_string_field(data, "key", context),
            version=version,
            message_index=MeerkatClient._require_non_negative_integer_field(
                data,
                "message_index",
                context,
            ),
            status=cast(Any, status),
            transcript_revision=MeerkatClient._require_string_field(
                data,
                "transcript_revision",
                context,
            ),
            commit=commit,
        )

    @staticmethod
    def _parse_instruction_revision_ref(data: Any, context: str) -> InstructionRevisionRef:
        data = MeerkatClient._require_dict(data, "revision", context)
        return InstructionRevisionRef(
            namespace=MeerkatClient._require_string_field(data, "namespace", context),
            key=MeerkatClient._require_string_field(data, "key", context),
            revision_id=MeerkatClient._require_string_field(data, "revision_id", context),
            content_sha256=MeerkatClient._require_string_field(
                data, "content_sha256", context
            ),
        )

    @staticmethod
    def _parse_instruction_activation_identity(
        data: Any, context: str
    ) -> InstructionActivationIdentity:
        data = MeerkatClient._require_dict(data, "identity", context)
        supersedes = data.get("supersedes")
        if supersedes is not None and not isinstance(supersedes, str):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: supersedes must be a string or null"
            )
        return InstructionActivationIdentity(
            activation_id=MeerkatClient._require_string_field(
                data, "activation_id", context
            ),
            revision=MeerkatClient._parse_instruction_revision_ref(
                data.get("revision"), f"{context}: revision"
            ),
            origin_session_id=MeerkatClient._require_string_field(
                data, "origin_session_id", context
            ),
            render_version=MeerkatClient._require_non_negative_integer_field(
                data, "render_version", context
            ),
            supersedes=supersedes,
        )

    @staticmethod
    def _parse_instruction_activation_record(
        data: Any, context: str
    ) -> InstructionActivationRecord:
        data = MeerkatClient._require_dict(data, "record", context)
        projection = MeerkatClient._require_dict(
            data.get("projection_witness"), "projection_witness", context
        )
        return InstructionActivationRecord(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            identity=MeerkatClient._parse_instruction_activation_identity(
                data.get("identity"), f"{context}: identity"
            ),
            activation_ordinal=MeerkatClient._require_non_negative_integer_field(
                data, "activation_ordinal", context
            ),
            projection_witness=InstructionActivationProjectionWitness(
                message_index=MeerkatClient._require_non_negative_integer_field(
                    projection, "message_index", context
                ),
                transcript_revision=MeerkatClient._require_string_field(
                    projection, "transcript_revision", context
                ),
            ),
        )

    @staticmethod
    def _parse_instruction_activation_key_state(
        data: Any, context: str
    ) -> InstructionActivationKeyState:
        data = MeerkatClient._require_dict(data, "key_state", context)
        expectation_data = MeerkatClient._require_dict(
            data.get("next_expectation"), "next_expectation", context
        )
        kind = MeerkatClient._require_string_field(expectation_data, "kind", context)
        if kind == "absent":
            expectation: InstructionActivationExpectation = InstructionActivationAbsent()
        elif kind == "effective":
            expectation = InstructionActivationEffective(
                activation_id=MeerkatClient._require_string_field(
                    expectation_data, "activation_id", context
                )
            )
        else:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: unsupported expectation kind {kind!r}"
            )
        next_supersedes = data.get("next_supersedes")
        if next_supersedes is not None and not isinstance(next_supersedes, str):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: next_supersedes must be a string or null",
            )
        return InstructionActivationKeyState(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            namespace=MeerkatClient._require_string_field(data, "namespace", context),
            key=MeerkatClient._require_string_field(data, "key", context),
            requires_explicit_child_activation=MeerkatClient._require_bool_field(
                data, "requires_explicit_child_activation", context
            ),
            next_expectation=expectation,
            effective_origin_local=(
                None
                if data.get("effective_origin_local") is None
                else MeerkatClient._parse_instruction_activation_record(
                    data.get("effective_origin_local"),
                    f"{context}: effective_origin_local",
                )
            ),
            chronological_head=(
                None
                if data.get("chronological_head") is None
                else MeerkatClient._parse_instruction_activation_record(
                    data.get("chronological_head"), f"{context}: chronological_head"
                )
            ),
            next_supersedes=next_supersedes,
        )

    @staticmethod
    def _parse_instruction_activation_receipt(data: Any) -> InstructionActivationReceipt:
        context = "Invalid instruction activation receipt"
        data = MeerkatClient._require_dict(data, "result", context)
        disposition = MeerkatClient._require_string_field(data, "disposition", context)
        if disposition not in {"applied", "duplicate"}:
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: unsupported disposition {disposition!r}"
            )
        return InstructionActivationReceipt(
            record=MeerkatClient._parse_instruction_activation_record(
                data.get("record"), f"{context}: record"
            ),
            disposition=cast(Any, disposition),
        )

    @staticmethod
    def _parse_instruction_activation_read_page(data: Any) -> InstructionActivationReadPage:
        context = "Invalid instruction activation read page"
        data = MeerkatClient._require_dict(data, "result", context)
        raw_records = data.get("records")
        if not isinstance(raw_records, list):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: records must be a list")
        next_offset = data.get("next_offset")
        if next_offset is not None and (
            not isinstance(next_offset, int) or isinstance(next_offset, bool) or next_offset < 0
        ):
            raise MeerkatError(
                "INVALID_RESPONSE", f"{context}: next_offset must be a non-negative integer or null"
            )
        return InstructionActivationReadPage(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            records=[
                MeerkatClient._parse_instruction_activation_record(
                    record, f"{context}: records[{index}]"
                )
                for index, record in enumerate(raw_records)
            ],
            key_state=(
                None
                if data.get("key_state") is None
                else MeerkatClient._parse_instruction_activation_key_state(
                    data.get("key_state"), f"{context}: key_state"
                )
            ),
            next_offset=next_offset,
        )

    @staticmethod
    def _parse_session_message(data: dict[str, Any]) -> SessionMessage:
        # Transcript truth fails closed: a message without its identity facts
        # (role, created_at) or with malformed collections is a wire-contract
        # violation, never coerced to ""/[] placeholder truth.
        context = "Invalid session message"
        MeerkatClient._validate_wire_history_row(data, context)
        role = MeerkatClient._require_string_field(data, "role", context)
        created_at = MeerkatClient._require_string_field(data, "created_at", context)
        content_value = (
            data.get("body")
            if role == "system_notice" and "content" not in data and "body" in data
            else data.get("content")
        )
        transcript_role = data.get("transcript_role")
        prompt_version = None
        if data.get("prompt_version") is not None:
            raw_prompt_version = MeerkatClient._require_dict(
                data.get("prompt_version"),
                "prompt_version",
                context,
            )
            version = MeerkatClient._require_non_negative_integer_field(
                raw_prompt_version,
                "version",
                f"{context}: prompt_version",
            )
            if version == 0:
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    f"{context}: prompt_version.version must be greater than zero",
                )
            prompt_version = SystemPromptVersionIdentity(
                key=MeerkatClient._require_string_field(
                    raw_prompt_version,
                    "key",
                    f"{context}: prompt_version",
                ),
                version=version,
            )
        instruction_activation = None
        if data.get("instruction_activation") is not None:
            instruction_activation = (
                MeerkatClient._parse_instruction_activation_identity(
                    data.get("instruction_activation"),
                    f"{context}: instruction_activation",
                )
            )
        return SessionMessage(
            role=role,
            created_at=created_at,
            kind=data.get("kind") if isinstance(data.get("kind"), str) else None,
            body=data.get("body") if isinstance(data.get("body"), str) else None,
            content=MeerkatClient._parse_content_input(content_value)
            if content_value is not None
            else None,
            transcript_role=cast(
                TranscriptUserRole | None,
                transcript_role,
            ),
            stop_reason=data.get("stop_reason"),
            interaction_id=data.get("interaction_id"),
            run_id=data.get("run_id"),
            assistant_message_id=data.get("assistant_message_id")
            if role == "block_assistant"
            else None,
            realtime_origin=MeerkatClient._parse_realtime_message_origin(
                data.get("realtime_origin"), f"{context}: realtime_origin"
            )
            if role == "block_assistant"
            else None,
            prompt_version=prompt_version,
            instruction_activation=instruction_activation,
            blocks=[
                MeerkatClient._parse_session_assistant_block(block)
                for block in MeerkatClient._require_list_field(data, "blocks", context)
            ]
            if role == "block_assistant"
            else [],
            results=[
                MeerkatClient._parse_session_tool_result(result, context)
                for result in MeerkatClient._require_list_field(
                    data, "results", context
                )
            ]
            if role == "tool_results"
            else [],
            raw=dict(data),
        )

    @staticmethod
    def _parse_session_tool_result(result: Any, context: str) -> SessionToolResult:
        MeerkatClient._validate_wire_tool_result(result, context)
        result = cast(dict[str, Any], result)
        is_error = result.get("is_error", False)
        return SessionToolResult(
            tool_use_id=MeerkatClient._require_string_field(
                result, "tool_use_id", context
            ),
            content=MeerkatClient._parse_content_input(result["content"]),
            is_error=is_error,
            settlement_failures=[
                ToolDispatchSettlementFailure(**item)
                for item in MeerkatClient._require_list_field(
                    result, "settlement_failures", context
                )
            ],
        )

    @staticmethod
    def _serialize_transcript_rewrite_message(
        message: TranscriptRewriteInputMessage,
    ) -> dict[str, Any]:
        if isinstance(message, SessionMessage):
            payload: dict[str, Any] = dict(message.raw)
            payload.update(
                {
                    "role": message.role,
                    "created_at": message.created_at,
                }
            )
            if message.kind is not None:
                payload["kind"] = message.kind
            if message.role == "user" and message.transcript_role is not None:
                payload["transcript_role"] = message.transcript_role
            if message.role == "system_notice":
                payload.pop("body", None)
                payload.pop("content", None)
                if message.body is not None:
                    payload["body"] = message.body
                elif message.content is not None:
                    payload["content"] = message.content
            else:
                if message.body is not None:
                    payload["body"] = message.body
                if message.content is not None:
                    payload["content"] = message.content
            if message.stop_reason is not None:
                payload["stop_reason"] = message.stop_reason
            if message.blocks:
                payload["blocks"] = [
                    MeerkatClient._serialize_session_assistant_block(block)
                    for block in message.blocks
                ]
            if message.results:
                payload["results"] = [
                    {
                        "tool_use_id": result.tool_use_id,
                        "content": result.content,
                        "is_error": result.is_error,
                        **(
                            {"settlement_failures": _wire_value(result.settlement_failures)}
                            if result.settlement_failures
                            else {}
                        ),
                    }
                    for result in message.results
                ]
            return payload
        return dict(message)

    @staticmethod
    def _serialize_session_assistant_block(
        block: SessionAssistantBlock,
    ) -> dict[str, Any]:
        raw_data = block.raw.get("data")
        data: dict[str, Any] = dict(raw_data) if isinstance(raw_data, dict) else {}
        if block.text is not None:
            data["text"] = block.text
        if block.id is not None:
            data["id"] = block.id
        if block.name is not None:
            data["name"] = block.name
        if block.args is not None:
            data["args"] = block.args
        if block.image_id is not None:
            data["image_id"] = block.image_id
        if block.blob_id is not None:
            raw_blob_ref = data.get("blob_ref")
            blob_ref = dict(raw_blob_ref) if isinstance(raw_blob_ref, dict) else {}
            blob_ref["blob_id"] = block.blob_id
            data["blob_ref"] = blob_ref
        if block.media_type is not None:
            data["media_type"] = block.media_type
        if block.width is not None:
            data["width"] = block.width
        if block.height is not None:
            data["height"] = block.height
        if block.revised_prompt is not None:
            data["revised_prompt"] = block.revised_prompt
        if block.meta is not None:
            data["meta"] = block.meta
        if block.source is not None:
            data["source"] = block.source
        payload = dict(block.raw)
        payload["block_type"] = block.block_type
        if block.block_type == "unknown" and "data" not in block.raw and not data:
            payload.pop("data", None)
        else:
            payload["data"] = data
        return payload

    @staticmethod
    def _parse_content_input(value: Any) -> SessionContentInput:
        if value is None:
            # Explicit `content: null` is a wire-contract violation (the
            # TypeScript and Rust surfaces reject it); never coalesce it into
            # empty-string transcript truth.
            raise MeerkatError("INVALID_RESPONSE", "content must not be null")
        if isinstance(value, list):
            return [
                MeerkatClient._parse_content_block(
                    block,
                    f"Invalid session content: content[{index}]",
                )
                for index, block in enumerate(value)
            ]
        if isinstance(value, str):
            return value
        raise MeerkatError(
            "INVALID_RESPONSE",
            "Invalid session content: expected string or content-block list",
        )

    @staticmethod
    def _parse_content_block(
        data: Any,
        context: str = "Invalid session content block",
    ) -> SessionContentBlock:
        block = MeerkatClient._validate_wire_content_block(data, context)
        # Keep the validated wire projection byte-for-byte meaningful. In
        # particular structured/unknown variants and media source payloads are
        # never collapsed into fabricated text/inline content.
        return cast(SessionContentBlock, dict(block))

    @staticmethod
    def _parse_session_assistant_block(data: dict[str, Any]) -> SessionAssistantBlock:
        context = "Invalid session assistant block"
        MeerkatClient._validate_wire_assistant_block(data, context)
        block_data = data.get("data", {})
        block_data = cast(dict[str, Any], block_data)
        blob_ref = block_data.get("blob_ref")
        blob_id = blob_ref.get("blob_id") if isinstance(blob_ref, dict) else None
        source_raw = block_data.get("source")
        source = dict(source_raw) if isinstance(source_raw, dict) else None
        return SessionAssistantBlock(
            block_type=MeerkatClient._require_string_field(data, "block_type", context),
            text=block_data.get("text"),
            id=block_data.get("id"),
            name=block_data.get("name"),
            args=block_data.get("args"),
            image_id=block_data.get("image_id"),
            blob_id=str(blob_id) if blob_id is not None else None,
            media_type=block_data.get("media_type"),
            width=block_data.get("width"),
            height=block_data.get("height"),
            revised_prompt=block_data.get("revised_prompt")
            if isinstance(block_data.get("revised_prompt"), dict)
            else None,
            meta=block_data.get("meta"),
            source=source,
            raw=dict(data),
        )

    @staticmethod
    def _parse_int(raw: Any, default: int = 0) -> int:
        try:
            return int(raw)
        except (TypeError, ValueError):
            return default

    @staticmethod
    def _parse_optional_string_map_field(
        raw: dict[str, Any], field: str, context: str
    ) -> dict[str, str]:
        if field not in raw:
            return {}
        value = raw[field]
        if not isinstance(value, dict):
            raise MeerkatError("INVALID_RESPONSE", f"{context}: {field} must be object")
        if not all(
            isinstance(key, str) and isinstance(item, str)
            for key, item in value.items()
        ):
            raise MeerkatError(
                "INVALID_RESPONSE",
                f"{context}: {field} keys and values must be strings",
            )
        return dict(value)

    @staticmethod
    def _parse_session_summary(s: dict[str, Any]) -> SessionSummary:
        context = "Invalid session/list response entry"
        return SessionSummary(
            session_id=MeerkatClient._require_string_field(s, "session_id", context),
            session_ref=MeerkatClient._optional_string_field(s, "session_ref", context),
            created_at=MeerkatClient._require_non_negative_integer_field(
                s, "created_at", context
            ),
            updated_at=MeerkatClient._require_non_negative_integer_field(
                s, "updated_at", context
            ),
            message_count=MeerkatClient._require_non_negative_integer_field(
                s, "message_count", context
            ),
            total_tokens=MeerkatClient._require_non_negative_integer_field(
                s, "total_tokens", context
            ),
            labels=MeerkatClient._parse_optional_string_map_field(s, "labels", context),
            is_active=MeerkatClient._require_bool_field(s, "is_active", context),
        )

    @staticmethod
    def _parse_session_details(s: Any) -> SessionDetails:
        context = "Invalid session/read response"
        data = MeerkatClient._require_dict(s, "result", context)
        return SessionDetails(
            session_id=MeerkatClient._require_string_field(data, "session_id", context),
            session_ref=MeerkatClient._optional_string_field(
                data, "session_ref", context
            ),
            created_at=MeerkatClient._require_non_negative_integer_field(
                data, "created_at", context
            ),
            updated_at=MeerkatClient._require_non_negative_integer_field(
                data, "updated_at", context
            ),
            message_count=MeerkatClient._require_non_negative_integer_field(
                data, "message_count", context
            ),
            labels=MeerkatClient._parse_optional_string_map_field(
                data, "labels", context
            ),
            is_active=MeerkatClient._require_bool_field(data, "is_active", context),
            model=MeerkatClient._require_string_field(data, "model", context),
            provider=MeerkatClient._require_string_field(data, "provider", context),
            last_assistant_text=MeerkatClient._optional_string_field(
                data, "last_assistant_text", context
            ),
            resolved_capabilities=MeerkatClient._parse_resolved_model_capabilities(
                data.get("resolved_capabilities")
            ),
        )

    @staticmethod
    def _parse_resolved_model_capabilities(
        raw: Any,
    ) -> ResolvedModelCapabilities | None:
        if not isinstance(raw, dict):
            return None
        required = [
            "vision",
            "image_input",
            "image_tool_results",
            "inline_video",
            "realtime",
            "web_search",
            "image_generation",
        ]
        if any(not isinstance(raw.get(field), bool) for field in required):
            return None
        return {
            "vision": raw["vision"],
            "image_input": raw["image_input"],
            "image_tool_results": raw["image_tool_results"],
            "inline_video": raw["inline_video"],
            "realtime": raw["realtime"],
            "web_search": raw["web_search"],
            "image_generation": raw["image_generation"],
        }

    @staticmethod
    def _parse_models_catalog(data: dict[str, Any]) -> ModelsCatalogResponse:
        # Fail closed on malformed shapes instead of silently coalescing them
        # (parity with the TypeScript SDK): a non-list `providers` or a
        # non-object entry is a broken response, not an empty catalog.
        providers_raw = data.get("providers")
        if not isinstance(providers_raw, list):
            raise MeerkatError(
                "INVALID_RESPONSE",
                "Invalid models/catalog response: providers must be a list",
            )
        providers: list[dict[str, Any]] = []
        for provider in providers_raw:
            if not isinstance(provider, dict):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    "Invalid models/catalog response: provider entries must be objects",
                )
            providers.append(provider)
        contract_version = MeerkatClient._parse_contract_version(
            data.get("contract_version"),
            "Invalid models/catalog response",
        )
        return {
            "contract_version": contract_version,
            "providers": providers,
        }

    @staticmethod
    def _parse_contract_version(raw: Any, context: str) -> dict[str, int]:
        def parse_component(value: Any, field: str) -> int:
            message = (
                f"{context}: contract_version.{field} must be non-negative integer"
            )
            if isinstance(value, bool):
                raise MeerkatError(
                    "INVALID_RESPONSE",
                    message,
                )
            if isinstance(value, int) and value >= 0:
                return value
            if isinstance(value, str) and value.isdigit():
                return int(value)
            raise MeerkatError(
                "INVALID_RESPONSE",
                message,
            )

        if isinstance(raw, dict):
            return {
                "major": parse_component(raw.get("major"), "major"),
                "minor": parse_component(raw.get("minor"), "minor"),
                "patch": parse_component(raw.get("patch"), "patch"),
            }
        if isinstance(raw, str):
            parts = raw.split(".")
            if len(parts) == 3:
                return {
                    "major": parse_component(parts[0], "major"),
                    "minor": parse_component(parts[1], "minor"),
                    "patch": parse_component(parts[2], "patch"),
                }
        raise MeerkatError(
            "INVALID_RESPONSE",
            f"{context}: missing contract_version",
        )
