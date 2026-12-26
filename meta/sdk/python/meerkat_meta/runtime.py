"""Meta runtime object — the running instance returned by the builder."""
from __future__ import annotations

import asyncio
import base64
import copy
import hashlib
import hmac
import itertools
import json
import logging
import math
import mimetypes
import re
import uuid
import warnings
from pathlib import Path
import time
from typing import TYPE_CHECKING, Any, AsyncIterator, Callable, Mapping, Sequence
from urllib import request as urllib_request
from urllib.error import HTTPError, URLError
from urllib.parse import quote as url_quote

from . import _instruction_origin
from ._approval_operations import GatingDecision, GatingMethod

if TYPE_CHECKING:
    from .identity_first_models import RegisteredSpec
    # Named by annotations below; the methods import them when they run.
    from .types import (
        EventQuery,
        HelperResult,
        MobRun,
        MobRunSnapshot,
        PersistedEvent,
        RichMemberSnapshot,
    )

_log = logging.getLogger("meerkat_meta")

# The wake contact a gateway's ``meta/cross_mob/peer_info`` gives with a
# socket member's endpoint: four text values, present together or not at
# all. ``meta/cross_mob/wire_local`` takes them with a ``remote_`` prefix.
_WAKE_CONTACT_KEYS = (
    "wake_contact_name",
    "wake_contact_peer_id",
    "wake_contact_address",
    "wake_contact_pubkey_b64",
)

from .agent_builder import CallbackDispatcher, SessionAgentBuilder
from .config.event_log import RETENTION_KEYS as _EVENT_LOG_RETENTION_KEYS
from .decisions import DecisionAttestation, DecisionPresentation, _refuse_inside_tool_callback
from .files import FileClient
from .errors import (
    CAPABILITY_UNAVAILABLE_CODE,
    CompletionCursorUnavailableError,
    REGISTERED_SPEC_CHANGED_CODE,
    MEMORY_BACKEND_UNAVAILABLE_CODE,
    MOB_EVENTS_STALE_CURSOR_CODE,
    EVENT_LOG_CURSOR_REFUSED_CODE,
    EventLogCursorRefusedError,
    STALE_DELIVERY_SCOPE_CODE,
    STORAGE_RESOLUTION_CODE,
    INIT_IN_PROGRESS_CODE,
    COMPOSITION_PROVENANCE_CODE,
    MEMBER_RELOAD_REQUIRED_CODE,
    MEMBER_RELOAD_REQUIRED_KIND,
    FLOW_ROLE_TARGETS_REFUSED_KIND,
    FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND,
    SYSTEM_ROW_PRUNE_REFUSED_KIND,
    TRANSCRIPT_REVISION_CONFLICT_KIND,
    TOOL_GRANT_REQUEST_REFUSED_KIND,
    MOB_HOST_OUTCOME_UNCERTAIN_KIND,
    REALM_MCP_OUTCOME_UNKNOWN_KIND,
    REALM_MCP_REFUSED_KIND,
    REALM_MCP_UNAVAILABLE_KIND,
    WORKGRAPH_CONFLICT_CODE,
    WORKGRAPH_UNAVAILABLE_CODE,
    IDENTITY_HISTORY_UNAVAILABLE_CODE,
    IDENTITY_HOST_ADOPTED_CODE,
    IDENTITY_REFUSED_CODE,
    IDENTITY_UNRESUMABLE_CODE,
    IDENTITY_WAKE_HELD_KINDS,
    IdentityRefusal,
    IdentityRefusedError,
    MOB_HOSTING_REFUSED_CODE,
    MobHostingRefusal,
    MobHostingRefusedError,
    CapabilityUnavailableError,
    CompositionProvenanceError,
    ContractMismatchError,
    FlowRoleTargetsNotAppliedError,
    FlowRoleTargetsRefusedError,
    FlowRunIdempotencyConflictError,
    MemberReloadRequiredError,
    SystemRowPruneRefusedError,
    TranscriptRevisionConflictError,
    ToolGrantRequestRefusedError,
    DecisionFieldInvalidError,
    MobHostOutcomeUncertainError,
    RealmMcpOutcomeUnknownError,
    RealmMcpRefusedError,
    RealmMcpUnavailableError,
    CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE,
    ConsoleTimelineReplayUnavailableError,
    RegisteredSpecChangedError,
    InitInProgressError,
    InitOutcomeUnknownError,
    MemoryBackendUnavailableError,
    MobEventsStaleError,
    NotConnectedError,
    RpcError,
    StaleScopeError,
    StorageResolutionError,
    TransportError,
    TransportReaderFailedError,
    GatewayChildEndedError,
    GatewayStartupCleanupError,
    GatewayTransportConflictError,
    IdentityHistoryUnavailableError,
    IdentityHostAdoptedError,
    IdentityUnresumableError,
    IdentityWakeHeldError,
    WorkGraphConflictError,
    WorkGraphUnavailableError,
    WORK_ORDER_EXCHANGE_REFUSED_CODE,
    WORK_ORDER_REFUSED_CODE,
    WorkOrderRefusal,
    WorkOrderRefusedError,
    announcement_error_from_rpc,
    work_order_exchange_error_from_rpc,
)
from .events import AgentEvent, MobEvent
from .identities import (
    AgentDirectoryPage,
    AgentPage,
    AgentRecord,
    AgentRef,
    AgentSet,
    AgentSpec,
    AgentToolsPage,
    CreateAgents,
    IdentityChangePlan,
    IdentityChangeRequest,
    IdentityChangeResult,
    IdentityChangesHold,
    IdentityOperation,
    IdentityOperationUnknown,
    IdentityRefused,
    IdentityWithdrawn,
    LaunchPreview,
    SourceEvidence,
    UpdateAgent,
    _operation_ref,
    _plan_params,
    _settle_preparation_params,
    _tools_read_params,
    identity_outcome_from_dict,
)
from .identity_first_models import (
    CompletionCursor,
    CompletionProgress,
    IdentityBootstrapStatus,
    _completion_cursor_from,
)
from .live import (
    LIVE_EXECUTION_IDENTITY_V1,
    ActiveLiveChannelConnection,
    ActiveLiveChannelHandle,
    ExperimentalLiveChannelStatus,
    LiveAssistantOutputAddress,
    LiveChannelHandle,
    LiveExecutionIdentityV1,
    LivePlaybackOwner,
    LivePlaybackOwnerReadiness,
    LivePlaybackCompleteResult,
    LiveReplacementRequired,
    PendingLiveChannelHandle,
    live_open_execution_identity_params,
    supports_live_execution_identity_v1,
    supports_live_execution_mode,
)
from ._sse import SseEvent, parse_sse_stream
from ._adopted_gateway import AdoptedGatewayTransport, GatewayStartFailure
from ._transport import (
    INIT_PROTOCOL_ACCEPTED_THEN_SETTLED,
    InitWatch,
    PersistentTransport,
    TransportTermination,
    checked_init_progress_handler,
)
from .models import DiscoverySpec
from .types import (
    MemberRunStopReceipt,
    AgentMemoryForgetResult,
    AgentMemoryKeepResult,
    AgentMemoryManifestResult,
    AgentMemoryPurgeResult,
    AgentMemoryRecallResult,
    AgentMemoryRecord,
    AgentMemoryRecordMeta,
    AgentMemoryUpdateResult,
    AgentMemoryVerdictsPage,
    CallToolResult,
    CapabilitiesResult,
    EVENT_LOG_RETENTION,
    FLOW_ROLE_TARGETS,
    FLOW_RUN_IDEMPOTENCY_KEY,
    HOSTED_MOBS,
    HostedMob,
    MOB_ADDRESSING,
    MOB_STANDING,
    MobBindHostResult,
    MobDestroyResult,
    MobHostStatus,
    MobLifecycleResult,
    MobRedefineResult,
    MobRevokeHostResult,
    MobStanding,
    DeliveryHistoryResult,
    DeliveryResult,
    GatingAlert,
    GatingAlertResult,
    GatingAuditEntry,
    GatingAuditPage,
    GatingDecisionResult,
    GatingEvaluateResult,
    GatingPendingEntry,
    GatingQuestionAnswer,
    GatingQuestionSet,
    GatingQuestionSetResult,
    GatingWithdrawResult,
    MemberHealth,
    MemberReleaseResult,
    MemberReloadResult,
    MemberSnapshot,
    MemoryIndexResult,
    MemoryQueryResult,
    MemoryStoreInfo,
    MobpackAgentDefinitionsResult,
    MobpackApplyOperationResult,
    MobpackCatalogsResult,
    MobpackDeployCommandResult,
    MobpackDeployResult,
    MobpackDraftDeleteResult,
    MobpackDraftGetResult,
    MobpackDraftHistoryResult,
    MobpackDraftListResult,
    MobpackDraftSaveResult,
    MobpackExportResult,
    MobpackImportResult,
    MobpackSkillsCatalogResult,
    MobpackSourceResult,
    MobpackTemplatesResult,
    MobpackToolsCatalogResult,
    MobpackValidationResult,
    MobStructuralEvent,
    ModelsCatalogResult,
    KICKOFF_NOTICES,
    KickoffNotices,
    PendingMemoryPromotion,
    PendingMemoryPromotionsResult,
    ProfileMemberSpawnResult,
    ReconcileEdgesReport,
    ReconcileResult,
    RediscoverReport,
    RoutingResolution,
    RuntimeRouteResult,
    ScheduleToolsResult,
    SendMessageResult,
    SpawnResult,
    StatusResult,
    SubscribeResult,
    WorkGraphAttentionBinding,
    WorkGraphAttentionReassignResult,
    WorkGraphEdge,
    WorkGraphEventEntry,
    WorkGraphGoalResult,
    WorkGraphItem,
    WorkGraphItemsResult,
    WorkGraphSnapshotResult,
    AnnounceResult,
    Announcement,
    AnnouncementAuditEntry,
    AnnouncementBatch,
    AnnouncementDeliveryObservation,
    AnnouncementMember,
    AnnouncementSource,
    AnnouncementSourcePutResult,
    AnnouncementSourceView,
    AnnouncementSubscription,
    AnnouncementSubscriptionChange,
    AnnouncementSubscriptionView,
    SourceAdvanceResult,
    AnnouncementEscalationsPage,
    AnnouncementMemberView,
    AnnouncementBatchHandling,
    AnnouncementDeclarationsView,
    AnnouncementRoleSelector,
    AnnouncementRoleTemplate,
    mob_hosts_from_dict,
    supports_flow_role_targets,
    supports_flow_run_idempotency_key,
)

from .work_orders import (
    WorkOrderExchange,
    WorkOrderFileResult,
    WorkOrderFollowedPair,
    WorkOrderOffer,
    WorkOrderOutcome,
    WorkOrderPage,
    WorkOrderRead,
    _work_order_operation_key,
    work_order_filter_params,
    work_order_followed_pairs,
    work_order_input_params,
    work_order_offer_params,
)

from ._client import _build_request as _rpc_request

_request_counter = itertools.count(1)
_IDENTITY_BOOTSTRAP_WAIT_TRANSPORT_HEADROOM_SECONDS = 5.0
# A bind or a revoke of a member host has the gateway wait for the host's
# answer before it answers: up to a minute for a bind, and up to two for a
# revoke, which has the host end the members placed on it first. The
# transport is told to wait at least this long for the answer: a caller that
# gives up first cannot tell a change that committed from one that did not.
_MOB_HOST_BIND_TRANSPORT_FLOOR_SECONDS = 90.0
_MOB_HOST_REVOKE_TRANSPORT_FLOOR_SECONDS = 150.0
# JSON-RPC 2.0 "method not found": an older gateway without the method.
_JSONRPC_METHOD_NOT_FOUND = -32601
# The feature capability of a keyed ``meta/send`` that takes ``handling_mode``.
_KEYED_SEND_HANDLING_MODE = "keyed_send_handling_mode"
# The mob announcement methods a Meta without sources serves. Any other
# ``meta/mob_announcements/*`` method came with sources, so method-not-found
# on it means the gateway's Meta does not support sources.
_ANNOUNCEMENT_METHODS_BEFORE_SOURCES = frozenset(
    "meta/mob_announcements/" + name
    for name in (
        "announce",
        "get",
        "subscriptions/put",
        "subscriptions/pause",
        "subscriptions/resume",
        "subscriptions/cancel",
        "subscriptions/get",
        "subscriptions/list",
        "deliveries/list",
        "deliveries/observe",
        "deliveries/reconcile",
    )
)
# Transport allowance beyond a server-side wait's own deadline, so the
# gateway's typed answer at the deadline arrives before the transport gives up.
_SERVER_WAIT_TRANSPORT_HEADROOM_SECONDS = 5.0
# The gateway's ``timeout_ms`` for ``meta/compact_member`` when the caller
# names none: the base of the transport deadline of such a call.
_COMPACT_MEMBER_DEFAULT_TIMEOUT_SECONDS = 60.0
# Transport allowance beyond ``meta/compact_member``'s ``timeout_ms``. The
# gateway holds the call past that deadline: for its own 5 s secondary
# observation budget, and for what it does outside the deadline (the two
# in-place rebuilds of the member and the transcript reads around them).
_COMPACT_MEMBER_TRANSPORT_HEADROOM_SECONDS = 30.0
# Backoff between exact-ticket observation retries after an admitted
# delivery's wait failed for a transport or RPC reason; bounded by the
# caller's remaining deadline.
_OBSERVATION_RETRY_INITIAL_SECONDS = 0.1
_OBSERVATION_RETRY_MAX_SECONDS = 2.0
# Failures of the observation itself, as opposed to the turn's typed outcome
# (failed, unknown, wait ended, deadline). The persistent transport reports a
# response timeout or a closed stdout as RuntimeError and a dead subprocess as
# an RPC error.
_OBSERVATION_FAILURES = (RpcError, TransportError, NotConnectedError, RuntimeError)


def _attach_admission(error: BaseException, admission: Any, ticket: str | None) -> None:
    """Record the admitted delivery on a failure raised after admission.

    The error keeps its type and is re-raised by the caller unchanged; only
    ``admission`` and ``ticket`` are added where not already set, so a caller
    can keep the receipt instead of redispatching the work."""
    try:
        if getattr(error, "admission", None) is None:
            error.admission = admission  # type: ignore[attr-defined]
        if getattr(error, "ticket", None) is None:
            error.ticket = ticket  # type: ignore[attr-defined]
    except AttributeError:
        # A custom exception type that rejects attribute assignment raises
        # AttributeError here and cannot carry the receipt; it still
        # propagates unchanged.
        pass
def _next_request_id(method: str) -> str:
    return f"{method}:{next(_request_counter)}"


# ``rt:{identity}:{generation}``: a generated runtime alias, which the gateway
# resolves to the durable identity it names (the generation is numeric).
_RUNTIME_ALIAS_GENERATION = re.compile(r"\+?[0-9]+")
_U64_MAX = 2**64 - 1


def _durable_member_alias(member: str) -> str:
    """The member id ``meta/run_flow`` echoes for a requested one: a generated
    runtime alias names its durable identity; any other id is kept."""
    if member.startswith("rt:"):
        identity, separator, generation = member[3:].rpartition(":")
        if (
            separator
            and identity
            and _RUNTIME_ALIAS_GENERATION.fullmatch(generation)
            and int(generation) <= _U64_MAX
        ):
            return identity
    return member


def _verify_finish_by(requested: Any, returned_item: Any, *, update: bool = False) -> None:
    """Confirm, by presence and type alone, that the gateway applied a finish-by request.

    A gateway that knows the field returns the target it stored; an older
    one returns none. The target's text is the gateway's: it is not read
    here, and no instant is compared.
    """
    if update and requested is None:
        return  # null is Keep, not Clear.
    item = returned_item if isinstance(returned_item, dict) else {}
    returned = item.get("finish_by")
    item_id, revision = item.get("id"), item.get("revision")
    # Keep only an intact, exact identity pair; never turn malformed response
    # data into an id/revision that a caller might use for recovery.
    context = (
        {"returned_item_id": item_id, "returned_item_revision": revision}
        if isinstance(item_id, str) and item_id.strip()
        and type(revision) is int and 0 <= revision <= 2**64 - 1
        else {}
    )
    expected = requested
    if update:
        if isinstance(requested, dict) and requested == {"op": "clear"}:
            expected = None
        elif isinstance(requested, dict) and set(requested) == {"op", "value"} and requested.get("op") == "set":
            expected = requested["value"]
        else:
            raise ContractMismatchError(
                "WorkGraph finish_by response cannot confirm the requested operation; "
                "the operation may already have committed", **context
            )
    if expected is None:
        matches = returned is None
    else:
        matches = isinstance(expected, str) and isinstance(returned, str)
    if not matches:
        raise ContractMismatchError(
            "WorkGraph finish_by was not confirmed by the gateway response; "
            "the operation may already have committed", **context
        )


def _role_targets_request(role_targets: Mapping[str, Sequence[str]]) -> dict[str, list[str]]:
    """The ``role_targets`` parameter: each role with its member ids."""
    request: dict[str, list[str]] = {}
    for role, members in role_targets.items():
        if not isinstance(role, str):
            raise TypeError("role_targets roles must be strings")
        if isinstance(members, str) or not all(isinstance(member, str) for member in members):
            raise TypeError(f"role_targets[{role!r}] must be a sequence of member id strings")
        request[role] = list(members)
    return request


def _role_targets_echoed(requested: dict[str, list[str]], echoed: Any) -> bool:
    """Whether ``meta/run_flow`` echoed the binding it was sent."""
    if not isinstance(echoed, dict) or set(echoed) != set(requested):
        return False
    for role, members in requested.items():
        echoed_members = echoed[role]
        if not isinstance(echoed_members, list) or not all(
            isinstance(member, str) for member in echoed_members
        ):
            return False
        if set(echoed_members) != {_durable_member_alias(member) for member in members}:
            return False
    return True


def _rpc_error_from_payload(
    err: dict[str, Any],
    *,
    request_id: str,
    method: str,
) -> RpcError:
    code = int(err.get("code", -1))
    message = str(err.get("message", err))
    data = err.get("data")
    data_kind = data.get("kind") if isinstance(data, dict) else None
    if code == CAPABILITY_UNAVAILABLE_CODE and data_kind == REALM_MCP_UNAVAILABLE_KIND:
        return RealmMcpUnavailableError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == -32603 and data_kind == REALM_MCP_OUTCOME_UNKNOWN_KIND:
        return RealmMcpOutcomeUnknownError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == -32602 and data_kind == REALM_MCP_REFUSED_KIND:
        return RealmMcpRefusedError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == -32602 and data_kind == MOB_HOST_OUTCOME_UNCERTAIN_KIND:
        return MobHostOutcomeUncertainError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == CAPABILITY_UNAVAILABLE_CODE:
        return CapabilityUnavailableError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == REGISTERED_SPEC_CHANGED_CODE:
        return RegisteredSpecChangedError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == STALE_DELIVERY_SCOPE_CODE:
        return StaleScopeError(
            message,
            mismatch=(data.get("mismatch") if isinstance(data, dict) else None),
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == MEMORY_BACKEND_UNAVAILABLE_CODE:
        return MemoryBackendUnavailableError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE:
        return ConsoleTimelineReplayUnavailableError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == WORKGRAPH_UNAVAILABLE_CODE:
        return WorkGraphUnavailableError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == WORKGRAPH_CONFLICT_CODE:
        return WorkGraphConflictError(
            message,
            detail=(data.get("detail") if isinstance(data, dict) else None),
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == STORAGE_RESOLUTION_CODE:
        return StorageResolutionError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == INIT_IN_PROGRESS_CODE:
        return InitInProgressError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == COMPOSITION_PROVENANCE_CODE:
        return CompositionProvenanceError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == IDENTITY_UNRESUMABLE_CODE:
        return IdentityUnresumableError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == IDENTITY_HISTORY_UNAVAILABLE_CODE:
        return IdentityHistoryUnavailableError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == IDENTITY_HOST_ADOPTED_CODE:
        return IdentityHostAdoptedError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if code == IDENTITY_REFUSED_CODE:
        refusal = IdentityRefusal.from_dict(data)
        if refusal is not None:
            return IdentityRefusedError(
                message,
                refusal=refusal,
                request_id=request_id,
                method=method,
                data=data,
            )
    if code == MOB_HOSTING_REFUSED_CODE:
        hosting_refusal = MobHostingRefusal.from_dict(data)
        if hosting_refusal is not None:
            return MobHostingRefusedError(
                message,
                refusal=hosting_refusal,
                request_id=request_id,
                method=method,
                data=data,
            )
    if code == WORK_ORDER_REFUSED_CODE:
        order_refusal = WorkOrderRefusal.from_dict(data)
        if order_refusal is not None:
            return WorkOrderRefusedError(
                message,
                refusal=order_refusal,
                request_id=request_id,
                method=method,
                data=data,
            )
    if code == WORK_ORDER_EXCHANGE_REFUSED_CODE:
        exchange_error = work_order_exchange_error_from_rpc(
            message, request_id=request_id, method=method, data=data
        )
        if exchange_error is not None:
            return exchange_error
    announcement_error = announcement_error_from_rpc(
        code, message, request_id=request_id, method=method, data=data
    )
    if announcement_error is not None:
        return announcement_error
    if (
        code == -32603
        and isinstance(data, dict)
        and data.get("kind") in IDENTITY_WAKE_HELD_KINDS
    ):
        return IdentityWakeHeldError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if (
        code == MEMBER_RELOAD_REQUIRED_CODE
        and isinstance(data, dict)
        and data.get("kind") == MEMBER_RELOAD_REQUIRED_KIND
    ):
        return MemberReloadRequiredError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if (
        code == -32602
        and isinstance(data, dict)
        and data.get("kind") == FLOW_ROLE_TARGETS_REFUSED_KIND
    ):
        return FlowRoleTargetsRefusedError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if (
        code == -32602
        and isinstance(data, dict)
        and data.get("kind") == FLOW_RUN_IDEMPOTENCY_CONFLICT_KIND
    ):
        return FlowRunIdempotencyConflictError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if (
        code == -32602
        and isinstance(data, dict)
        and data.get("kind") == SYSTEM_ROW_PRUNE_REFUSED_KIND
    ):
        return SystemRowPruneRefusedError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if (
        code == -32602
        and isinstance(data, dict)
        and data.get("kind") == TRANSCRIPT_REVISION_CONFLICT_KIND
    ):
        return TranscriptRevisionConflictError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    if (
        code == -32602
        and isinstance(data, dict)
        and data.get("kind") == TOOL_GRANT_REQUEST_REFUSED_KIND
    ):
        return ToolGrantRequestRefusedError(
            message,
            request_id=request_id,
            method=method,
            data=data,
        )
    base = RpcError(
        code=code,
        message=message,
        request_id=request_id,
        method=method,
        data=data,
    )
    # A field or a rule this SDK does not list stays the plain error.
    field_invalid = DecisionFieldInvalidError.from_rpc_error(base)
    if field_invalid is not None:
        return field_invalid
    if code == MOB_EVENTS_STALE_CURSOR_CODE:
        return MobEventsStaleError.from_rpc_error(base)
    if code == EVENT_LOG_CURSOR_REFUSED_CODE:
        # A kind this SDK does not list stays the plain error.
        cursor_refused = EventLogCursorRefusedError.from_rpc_error(base)
        if cursor_refused is not None:
            return cursor_refused
    return base


def _read_upload_source(
    source: bytes | bytearray | memoryview | str | Path,
    *,
    media_type: str | None = None,
    filename: str | None = None,
) -> tuple[bytes, str, str]:
    if isinstance(source, (str, Path)):
        path = Path(source)
        data = path.read_bytes()
        resolved_filename = filename or path.name or "attachment"
        resolved_media_type = media_type or mimetypes.guess_type(resolved_filename)[0]
    else:
        data = bytes(source)
        resolved_filename = filename or "attachment.bin"
        resolved_media_type = media_type or mimetypes.guess_type(resolved_filename)[0]
    return data, resolved_media_type or "application/octet-stream", resolved_filename


def _normalize_upload_item(
    item: Any,
    index: int,
) -> tuple[bytes, str, str]:
    if isinstance(item, dict):
        source = item.get("data", item.get("bytes", item.get("path", item.get("file"))))
        if source is None:
            raise ValueError("attachment dict requires data, bytes, path, or file")
        return _read_upload_source(
            source,
            media_type=item.get("media_type"),
            filename=item.get("filename"),
        )
    if isinstance(item, tuple) and len(item) in (2, 3):
        source = item[0]
        media_type = str(item[1]) if item[1] is not None else None
        filename = str(item[2]) if len(item) == 3 and item[2] is not None else None
        return _read_upload_source(source, media_type=media_type, filename=filename)
    if isinstance(item, (str, Path)):
        return _read_upload_source(item)
    filename = f"attachment-{index + 1}.png"
    return _read_upload_source(item, media_type="image/png", filename=filename)


class JobsHandle:
    """Safe application-facing durable-job surface."""

    def __init__(self, runtime: MetaRuntime) -> None:
        self._runtime = runtime

    async def get(self, job_id: str) -> Any:
        return await self._runtime._rpc("jobs/get", {"job_id": job_id})

    async def list(
        self,
        *,
        session_id: str,
        limit: int | None = None,
    ) -> Any:
        params: dict[str, Any] = {"session_id": session_id}
        if limit is not None:
            params["limit"] = limit
        return await self._runtime._rpc("jobs/list", params)

    async def cancel(self, job_id: str) -> Any:
        return await self._runtime._rpc("jobs/cancel", {"job_id": job_id})

    async def progress(self, job_id: str) -> Any:
        return await self._runtime._rpc("jobs/progress", {"job_id": job_id})

    async def result(self, job_id: str) -> Any:
        return await self._runtime._rpc("jobs/result", {"job_id": job_id})

    async def artifacts(self, job_id: str) -> Any:
        return await self._runtime._rpc("jobs/artifacts", {"job_id": job_id})

    async def retry(self, job_id: str, *, retry_due_at_ms: int) -> Any:
        return await self._runtime._rpc(
            "jobs/retry",
            {"job_id": job_id, "retry_due_at_ms": retry_due_at_ms},
        )

    async def health(self) -> Any:
        return await self._runtime._rpc("jobs/health", {})

    async def subscribe(
        self,
        job_id: str,
        *,
        subscription_id: str,
        session_id: str,
        delivery: dict[str, Any],
    ) -> Any:
        return await self._runtime._rpc(
            "jobs/subscribe",
            {
                "job_id": job_id,
                "subscription_id": subscription_id,
                "session_id": session_id,
                "delivery": delivery,
            },
        )

    async def unsubscribe(self, job_id: str, *, subscription_id: str) -> Any:
        return await self._runtime._rpc(
            "jobs/unsubscribe",
            {"job_id": job_id, "subscription_id": subscription_id},
        )


class MonitorsHandle:
    """Durable monitor convenience surface; lifecycle remains job-owned."""

    def __init__(self, runtime: MetaRuntime) -> None:
        self._runtime = runtime

    async def start(
        self,
        *,
        session_id: str,
        submission_key: str,
        command: str,
        timeout_secs: int,
        restart_class: str,
        delivery: dict[str, Any],
        protocol: str = "framed_jsonl",
        working_dir: str | None = None,
        max_line_bytes: int | None = None,
        max_notifications_per_window: int | None = None,
        notification_window_ms: int | None = None,
        max_retained_diagnostic_bytes: int | None = None,
    ) -> Any:
        params: dict[str, Any] = {
            "session_id": session_id,
            "submission_key": submission_key,
            "command": command,
            "timeout_secs": timeout_secs,
            "protocol": protocol,
            "restart_class": restart_class,
            "delivery": delivery,
        }
        for key, value in (
            ("working_dir", working_dir),
            ("max_line_bytes", max_line_bytes),
            ("max_notifications_per_window", max_notifications_per_window),
            ("notification_window_ms", notification_window_ms),
            ("max_retained_diagnostic_bytes", max_retained_diagnostic_bytes),
        ):
            if value is not None:
                params[key] = value
        return await self._runtime._rpc("monitors/start", params)


class MobsHandle:
    """The mobs of the host this runtime talks to (``meta/mobs/*``).

    ``create`` adds a mob to the host, ``list`` and ``get`` read what the
    host has, ``standing`` says whether one is idle, ``lifecycle`` stops or
    resumes one, ``redefine`` replaces its definition and ``destroy`` removes
    it. Each call asks the gateway:
    nothing is kept between calls, so an entry is what the gateway said when
    it was asked. To work with one of the mobs, name it:
    ``runtime.mob(entry.mob_id)``.

    The gateway must advertise the ``hosted_mobs`` feature capability:
    without it every call here raises :class:`CapabilityUnavailableError`
    and sends nothing. A refusal of the calls' own raises
    :class:`MobHostingRefusedError`; a mob the host does not have is a plain
    :class:`RpcError` (data ``kind`` ``foreign_mob_target``).
    """

    def __init__(self, runtime: MetaRuntime) -> None:
        self._runtime = runtime

    async def _call(self, method: str, params: dict[str, Any] | None = None) -> Any:
        await self._runtime._require_feature(
            HOSTED_MOBS,
            method=method,
            without="this gateway does not serve the mobs of a host (meta/mobs/*)",
        )
        return await self._runtime._rpc(method, params)

    async def create(self, mob_config: str) -> HostedMob:
        """Create a mob on this host from its definition and return its entry.

        ``mob_config`` is the mob definition as TOML text, the form a launch
        takes; the new mob's id is the definition's ``[mob] id``. An id a mob
        of the host already has raises :class:`MobHostingRefusedError`
        (``mob_exists``).
        """
        if not isinstance(mob_config, str):
            raise TypeError("mob_config must be the mob definition as TOML text")
        raw = await self._call("meta/mobs/create", {"mob_config": mob_config})
        return HostedMob.from_dict(raw.get("mob") if isinstance(raw, dict) else None)

    async def list(self) -> list[HostedMob]:
        """Every mob of the host, the launch's own mob first. Loads no mob:
        it answers from the host's records, so a mob that is not loaded is
        listed as ``stopped`` when the records keep its stop and as
        ``dormant`` otherwise."""
        raw = await self._call("meta/mobs/list")
        mobs = raw.get("mobs") if isinstance(raw, dict) else None
        if not isinstance(mobs, list):
            raise ContractMismatchError("meta/mobs/list returned no list of mobs")
        return [HostedMob.from_dict(mob) for mob in mobs]

    async def get(self, mob_id: str) -> HostedMob:
        """The entry of one mob of the host. Loads the mob when the host
        created it and it is not loaded, as its store has it (a stopped mob
        loads stopped and nothing is started); a mob one of the host's
        agents created is answered from the host's records and not loaded.
        A load that fails raises what :meth:`lifecycle` would raise for that
        mob, unless the host's records show the mob quarantined: the entry
        then says so."""
        if not isinstance(mob_id, str):
            raise TypeError("mob_id must be a string")
        raw = await self._call("meta/mobs/get", {"mob_id": mob_id})
        return HostedMob.from_dict(raw.get("mob") if isinstance(raw, dict) else None)

    async def standing(self, mob_id: str) -> MobStanding:
        """Where one mob of the host stands (``meta/mobs/standing``): idle,
        busy, or not known to be either, as Meerkat itself answers it for
        the mob.

        ``result.is_idle`` is true only for the word ``idle``: nothing is in
        flight in the mob and every piece of evidence of that was read.
        ``busy`` is a mob with work in flight or owed. ``unknown`` is a mob
        with nothing counted in flight whose evidence was not all read:
        ``result.causes`` names each piece that was missing, and it is never
        empty for an ``unknown``. A mob that is not loaded is answered from
        the host's records (``dormant``, ``stopped``, ``quarantined``,
        ``held``) without counts, and nothing is loaded for the call.

        A loaded mob's actor is asked on its own loop, and the gateway
        bounds the wait for the answer. A mob whose members own no mob with
        members is asked once: the call costs that mob one command. A mob
        whose members do is read together with the loaded mobs they own,
        each asked once or twice, under the same bound, and the answer may
        then carry ``composed``. The call speaks to
        the stdio gateway as its host, which reads Meerkat's verdict. A
        Console answers a caller who is no administrator of its access
        configuration ``members_not_visible`` for a loaded mob, without
        asking the mob, and beside it the standing of the members that
        caller's rules show it by the roster's own record
        (:attr:`MobStanding.members_standing`).

        The gateway must advertise the ``mob_standing`` feature capability
        beside ``hosted_mobs``; without it the call raises
        :class:`CapabilityUnavailableError` and sends nothing. A mob the
        host does not have raises :class:`RpcError` (data ``kind``
        ``foreign_mob_target``).
        """
        if not isinstance(mob_id, str):
            raise TypeError("mob_id must be a string")
        method = "meta/mobs/standing"
        await self._runtime._require_feature(
            HOSTED_MOBS,
            method=method,
            without="this gateway does not serve the mobs of a host (meta/mobs/*)",
        )
        await self._runtime._require_feature(
            MOB_STANDING,
            method=method,
            without="this gateway does not answer a mob's standing (meta/mobs/standing)",
        )
        return MobStanding.from_dict(await self._runtime._rpc(method, {"mob_id": mob_id}))

    async def lifecycle(self, mob_id: str, action: str) -> MobLifecycleResult:
        """Stop or resume a mob of the host (``meta/mobs/lifecycle``).

        ``action`` is ``"stop"`` or ``"resume"``: the mob's own stop and
        resume. The answer is the mob's entry and, for a stop, its stop
        report; a stop answered without one raises
        :class:`ContractMismatchError`. The launch's own mob is not stopped
        or resumed through this call: it raises
        :class:`MobHostingRefusedError` (``default_mob``).
        """
        if not isinstance(mob_id, str):
            raise TypeError("mob_id must be a string")
        if action not in ("stop", "resume"):
            raise ValueError('action must be "stop" or "resume"')
        result = MobLifecycleResult.from_dict(
            await self._call("meta/mobs/lifecycle", {"mob_id": mob_id, "action": action})
        )
        if action == "stop" and result.stop_report is None:
            # The wire answers a stop with the mob's stop report.
            raise ContractMismatchError(
                "meta/mobs/lifecycle answered a stop without its stop_report"
            )
        return result

    async def redefine(
        self, mob_id: str, mob_config: str, expected_revision: int
    ) -> MobRedefineResult:
        """Replace the definition of a mob of the host (``meta/mobs/redefine``).

        ``mob_config`` is the new definition as TOML text;
        ``expected_revision`` is the revision the update is made against, so
        an update against a definition that moved is refused (with the
        revision the host found). Read it from ``get(mob_id).revision``; a
        dormant mob has none until a call of its handle that reads the mob
        (``runtime.mob(mob_id).status()``, for one) has loaded it. The
        answer is the mob's entry and the receipt of the update.

        A definition is changed on a stopped mob: stop the mob, redefine it,
        resume it. A mob that is not stopped raises
        :class:`MobHostingRefusedError` (``mob_not_stopped``), and so does
        the launch's own mob (``default_mob``): its definition is the
        launch's. A stopped mob that still holds something raises it with
        ``mob_busy`` and ``retryable`` true: repeat the call once what its
        detail names has ended.
        """
        if not isinstance(mob_id, str):
            raise TypeError("mob_id must be a string")
        if not isinstance(mob_config, str):
            raise TypeError("mob_config must be the mob definition as TOML text")
        if isinstance(expected_revision, bool) or not isinstance(expected_revision, int):
            raise TypeError("expected_revision must be an integer")
        if expected_revision < 0:
            raise ValueError("expected_revision must not be negative")
        return MobRedefineResult.from_dict(
            await self._call(
                "meta/mobs/redefine",
                {
                    "mob_id": mob_id,
                    "mob_config": mob_config,
                    "expected_revision": expected_revision,
                },
            )
        )

    async def destroy(self, mob_id: str) -> MobDestroyResult:
        """Destroy a mob of the host and remove its storage
        (``meta/mobs/destroy``).

        The launch's own mob cannot be destroyed while the launch names it:
        that raises :class:`MobHostingRefusedError` (``default_mob``).
        """
        if not isinstance(mob_id, str):
            raise TypeError("mob_id must be a string")
        return MobDestroyResult.from_dict(
            await self._call("meta/mobs/destroy", {"mob_id": mob_id})
        )


class IdentitiesHandle:
    """Long-term agents from host code: one call per ``meta/identity/*``
    method (``runtime.identities``).

    Every agent of the mob is read and changed here the same way, whoever
    asked for it and by whatever route it came to exist. A change is named
    by your ``request_id``: the same id and request return the same state
    and commit at most once, so a retry after a lost answer is safe, and
    another request under the same id is refused ``operation_reused``.

    A change returns :class:`~meerkat_meta.identities.IdentityDone`,
    :class:`~meerkat_meta.identities.IdentityPendingDecision` (a person must
    decide: a normal answer, read it later with :meth:`operation`) or
    :class:`~meerkat_meta.identities.IdentityPendingPreparation` (the host
    prepares the agent, then :meth:`settle_preparation`). Every
    refusal of every call raises
    :class:`~meerkat_meta.errors.IdentityRefusedError` with the typed
    ``kind``, ``field`` and ``detail``; nothing of a refused change was
    written. Params the gateway cannot read are that error too
    (``invalid_request``). A candidate launch refuses every write before the
    family is reached, with the gateway-wide
    :class:`~meerkat_meta.errors.AnnouncementRefusedError`
    (``kind`` ``candidate_launch``). A read never wakes an agent.

    The private stdio ``instruction_origin_*`` calls have a separate contract.
    They return wire dictionaries, reject malformed inputs with ``ValueError`
    and report gateway refusals as redacted ``RpcError`` instances. Reconcile
    the operation and host archive after a lost answer before retrying.
    """

    def __init__(self, runtime: MetaRuntime) -> None:
        self._runtime = runtime

    async def _change(self, method: str, params: dict[str, Any]) -> IdentityChangeResult:
        raw = await self._runtime._rpc(method, params)
        outcome = identity_outcome_from_dict(raw)
        if isinstance(outcome, IdentityRefused):
            # One error for a refusal, however the gateway carried it.
            refusal = outcome.refusal
            raise IdentityRefusedError(
                refusal.detail or f"identity change refused: {refusal.kind}",
                refusal=refusal,
                method=method,
                data=raw,
            )
        return outcome

    async def instruction_origin_reserve(
        self,
        *,
        name: str,
        request_id: str,
        expected_spec_digest: str,
        source: dict[str, Any],
        words: str,
        include_forks: bool,
        archive: _instruction_origin.Archive,
    ) -> dict[str, Any]:
        """Save one selected whole message as the agent's sole instruction.

        A host operator must explicitly include forks. Supply the authenticated
        source in native wire form, with a UTC timestamp as emitted by the
        gateway. The private archive must check the exact source, bytes, agent
        and audience and durably record each reserve and committed callback
        before returning exactly ``{"accepted": True}``. It receives no words.

        A committed ``change`` can have ``pending=None`` if another edit advanced
        the revision or recording the link failed. A synchronous host write
        may finish after a timeout or cancellation. Reconcile both the archive
        and native operation before considering another edit.
        """
        _refuse_inside_tool_callback()
        call = _instruction_origin.Call(
            _instruction_origin.RESERVE,
            {
                "name": name,
                "request_id": request_id,
                "expected_spec_digest": expected_spec_digest,
                "source": source,
                "words": words,
                "include_forks": include_forks,
            },
            archive,
        )
        return await self._runtime._rpc(call.method, call.params, origin_call=call)

    async def instruction_origin_complete(
        self, *, pending: dict[str, Any], archive: _instruction_origin.Archive,
    ) -> dict[str, Any]:
        """After application, durably complete the independently retained pending link.

        The archive must match the original, reservation and fresh commit,
        check permission and accept the complete callback only once.
        """
        _refuse_inside_tool_callback()
        call = _instruction_origin.Call(
            _instruction_origin.COMPLETE, {"pending": pending}, archive
        )
        return await self._runtime._rpc(call.method, call.params, origin_call=call)

    async def instruction_origin_verify(
        self,
        *,
        reader: dict[str, Any],
        link: dict[str, Any],
        archive: _instruction_origin.Archive,
    ) -> dict[str, Any]:
        """Check one private read by an authenticated qualified human.

        On every disclose callback the host must reopen its own completed
        record and check the reader and current permission. A verified reply
        contains no original and grants no later permission.
        """
        _refuse_inside_tool_callback()
        call = _instruction_origin.Call(
            _instruction_origin.VERIFY, {"reader": reader, "link": link}, archive
        )
        return await self._runtime._rpc(call.method, call.params, origin_call=call)

    async def create(
        self,
        agents: Sequence[AgentSpec],
        *,
        request_id: str,
        proposer: str | None = None,
        source_evidence: SourceEvidence | None = None,
    ) -> IdentityChangeResult:
        """Create 1 to 256 long-term agents, all or nothing.

        Each :class:`~meerkat_meta.identities.AgentSpec` names a unique
        ``name`` and a ``profile`` of the mob; the agents may name each other
        as ``peers``. A new agent is dormant: nothing is loaded and nothing
        wakes until its first delivery or its ``first_message``. Each
        agent's outcome carries its ``spec_digest`` and its ``seat``
        (``owed`` when its first message did not start: the agent exists and
        is seated without a restart at its next delivery). A removed
        agent's name is never available again (``name_taken``). On a
        governed runtime a create that gives a ``first_message`` is refused
        before anything is written (``unsupported`` at
        ``agents[i].first_message``).
        """
        request = CreateAgents(
            agents=agents,
            request_id=request_id,
            proposer=proposer,
            source_evidence=source_evidence,
        )
        return await self._change("meta/identity/create", request.to_dict())

    async def update(
        self,
        name: str,
        *,
        expected_spec_digest: str,
        request_id: str,
        set: AgentSet | None = None,  # noqa: A002 - the request's own name
        peers_add: Sequence[str] = (),
        peers_remove: Sequence[str] = (),
        proposer: str | None = None,
        source_evidence: SourceEvidence | None = None,
    ) -> IdentityChangeResult:
        """Change one long-term agent.

        ``expected_spec_digest`` is the agent's ``spec_digest`` as you read
        it: an agent that changed meanwhile refuses ``stale_spec``, whose
        ``details`` carry ``current_digest``. ``set`` is what changes
        (:class:`~meerkat_meta.identities.AgentSet`). The agent's outcome
        carries its new ``spec_digest`` and, for an instructions change,
        ``instructions`` (:class:`~meerkat_meta.identities.InstructionOutcome`):
        the new text is in the record at once and reaches the agent at its
        next run; a run that starts within moments of the change may still
        use the earlier instructions; earlier instructions are never
        rewritten. A profile change moves the agent to that profile's model
        and tools on the same conversation. An agent the host's
        configuration declares refuses ``owner_read_only``: change it there,
        or :meth:`adopt` it first.
        """
        request = UpdateAgent(
            name=name,
            expected_spec_digest=expected_spec_digest,
            request_id=request_id,
            set=set if set is not None else AgentSet(),
            peers_add=peers_add,
            peers_remove=peers_remove,
            proposer=proposer,
            source_evidence=source_evidence,
        )
        return await self._change("meta/identity/update", request.to_dict())

    async def _change_one(
        self,
        change: str,
        name: str,
        expected_spec_digest: str,
        request_id: str,
        proposer: str | None,
        source_evidence: SourceEvidence | None,
    ) -> IdentityChangeResult:
        request = AgentRef(
            name=name,
            expected_spec_digest=expected_spec_digest,
            request_id=request_id,
            proposer=proposer,
            source_evidence=source_evidence,
        )
        return await self._change(f"meta/identity/{change}", request.to_dict())

    async def archive(
        self,
        name: str,
        *,
        expected_spec_digest: str,
        request_id: str,
        proposer: str | None = None,
        source_evidence: SourceEvidence | None = None,
    ) -> IdentityChangeResult:
        """Stop a long-term agent and keep it: its name, record,
        conversation and memory stay, messages to it are refused, and
        :meth:`unarchive` brings it back. An agent that still owns mobs it
        created (a mob a member release recorded as kept does not count)
        is not archived: the call is refused ``owns_mobs``
        (``details["count"]``, and ``details["mobs"]`` for the host, or
        ``details["may_be_incomplete"]`` for a caller that is not given the
        mobs), and
        nothing is changed; have the agent destroy its mobs first, or keep
        the agent. Like any agent that leaves, it is
        owed the harvest and distillation of its last conversation, an exit
        interview and the retirement hook (cause ``unlisted``); no order is
        promised between them and this answer. The schedules that target it
        are paused with it. Each attempt while archived reports the
        schedules paused for this agent (``schedules``). While
        it is archived no schedule is pointed at it through Meta: the
        agents' schedule tools and the Console refuse a create or an update
        that would (``identity_archived``)."""
        return await self._change_one(
            "archive", name, expected_spec_digest, request_id, proposer, source_evidence
        )

    async def unarchive(
        self,
        name: str,
        *,
        expected_spec_digest: str,
        request_id: str,
        proposer: str | None = None,
        source_evidence: SourceEvidence | None = None,
    ) -> IdentityChangeResult:
        """Bring an archived agent back, on its archived conversation and
        its current instructions. Refused ``not_archived`` for an agent that
        is not archived. The schedules its archive paused are resumed, and
        each attempt reports the agent's schedules that are
        active after the call (``schedules``), one somebody resumed by name
        while it was archived included; a schedule somebody paused by name
        stays paused."""
        return await self._change_one(
            "unarchive", name, expected_spec_digest, request_id, proposer, source_evidence
        )

    async def remove(
        self,
        name: str,
        *,
        expected_spec_digest: str,
        request_id: str,
        proposer: str | None = None,
        source_evidence: SourceEvidence | None = None,
    ) -> IdentityChangeResult:
        """Remove a long-term agent for good. Its name can never be used
        again; its conversation and memory are kept and no other agent can
        reach them. It is owed what an archive owes (the harvest and
        distillation of its last conversation, an exit interview, the
        retirement hook); a removal of an archived agent owes nothing more.
        Each attempt reports the schedules ended on that pass
        (``schedules``). An agent that still owns mobs it created
        is not removed: the call is refused ``owns_mobs``, as its archive
        is, and nothing is changed. Use :meth:`archive` when it may be
        needed later."""
        return await self._change_one(
            "remove", name, expected_spec_digest, request_id, proposer, source_evidence
        )

    async def adopt(
        self,
        name: str,
        *,
        expected_spec_digest: str,
        request_id: str,
        proposer: str | None = None,
        source_evidence: SourceEvidence | None = None,
    ) -> IdentityChangeResult:
        """Release an agent from configuration: from now on it is changed
        at run time and configuration no longer declares it.

        The agent keeps its name, its conversation, its memory and the
        peers it has. ``expected_spec_digest`` is its ``spec_digest`` as
        :meth:`get` or :meth:`list` read it. The same ``request_id`` and
        request return the same state, so a retry is safe. Refused
        ``not_adoptable`` (``details["reason"]`` says why; an agent that is
        changed at run time already answers ``nothing_to_adopt``) and the
        retryable ``declared_apply_open`` while the host's configuration is
        being applied. Stop declaring the agent in configuration once the
        adoption committed.
        """
        return await self._change_one(
            "adopt", name, expected_spec_digest, request_id, proposer, source_evidence
        )

    async def settle_preparation(
        self, name: str, *, request_id: str
    ) -> IdentityChangeResult:
        """Say that the host has prepared an agent that awaited it.

        A create of an agent of a profile whose preparation the launch's
        policy names ``required`` answers ``pending_preparation``: the
        agent reads ``readiness`` ``preparation_pending``, takes no
        delivery and runs nothing. Prepare what it needs, then settle it:
        the agent is seated dormant and its first message, if it has one,
        runs once. The outcome's agent carries its ``seat``: ``owed`` when
        its seat did not start (it is seated without a restart when the
        mob drives its owed seats again). The same ``request_id`` and
        ``name`` answer the same result and write nothing.

        Only the host's operator settles a preparation. Refused
        ``preparation_not_pending`` for an agent that awaits none (seated,
        archived, settled before), ``identity_unknown`` for a name no agent
        holds, ``owner_read_only`` for an agent the host's configuration
        declares with a preparation (its declaration settles it), and
        ``change_denied`` on a launch without an enabled policy. A host
        that cannot prepare an agent leaves it pending or removes it
        (:meth:`remove`).
        """
        return await self._change(
            "meta/identity/settle_preparation",
            _settle_preparation_params(name, request_id),
        )

    async def withdraw(
        self, *, request_id: str | None = None, operation_id: str | None = None
    ) -> IdentityWithdrawn:
        """Withdraw a change whose decision is still held; nothing of it is
        written. Name the change by your own ``request_id`` or by the
        ``operation_id`` its outcome named: exactly one. Refused
        ``decision_not_found`` when no decision is held for it."""
        params = _operation_ref(request_id, operation_id)
        return IdentityWithdrawn.from_dict(
            await self._runtime._rpc("meta/identity/withdraw", params)
        )

    async def changes_hold(
        self, held: bool, *, reason: str | None = None
    ) -> IdentityChangesHold:
        """Hold the mob's changes of agents (``held=True``) or release them.

        While held, every change is refused the retryable ``changes_held``
        and nothing of it is written. The hold does not survive a restart of
        the host: a host that means to keep changes held sets the hold again
        as soon as its start has answered, before it serves callers. The
        start itself is not held: what a launch carries out before this call
        (a held change that was approved, a change asked by an agent a
        schedule wakes) is carried out. ``reason`` is for the host's own
        record.
        """
        params: dict[str, Any] = {"held": held}
        if reason is not None:
            params["reason"] = reason
        return IdentityChangesHold.from_dict(
            await self._runtime._rpc("meta/identity/changes_hold", params)
        )

    async def list(
        self,
        *,
        profile: str | None = None,
        include_archived: bool = False,
        after: str | None = None,
    ) -> AgentPage:
        """One page of the mob's agents, in one stable order.

        Every agent is listed the same way, whoever asked for it and by
        whatever route it came to exist. ``profile`` keeps only agents of
        that profile; archived agents are listed only with
        ``include_archived``; ``after`` is the previous page's ``next``.
        Each :class:`~meerkat_meta.identities.AgentSummary` carries the
        ``spec_digest`` a change names. Never wakes an agent.
        """
        params: dict[str, Any] = {"include_archived": include_archived}
        if profile is not None:
            params["profile"] = profile
        if after is not None:
            params["after"] = after
        return AgentPage.from_dict(await self._runtime._rpc("meta/identity/list", params))

    async def get(self, name: str) -> AgentRecord:
        """One agent in full: what :meth:`list` says of it, and its
        instructions, context, labels and peers. Refused
        ``identity_unknown`` for a name no agent has. Never wakes the
        agent."""
        return AgentRecord.from_dict(
            await self._runtime._rpc("meta/identity/get", {"name": name})
        )

    async def operation(
        self, *, request_id: str | None = None, operation_id: str | None = None
    ) -> IdentityOperation:
        """The state of one change: read it after a lost answer, or to
        learn what became of a held decision.

        Name it by your own ``request_id`` or by the ``operation_id`` an
        outcome named: exactly one. Answers the change's outcome
        (:class:`~meerkat_meta.identities.IdentityDone`,
        :class:`~meerkat_meta.identities.IdentityPendingDecision`,
        :class:`~meerkat_meta.identities.IdentityPendingPreparation`, or
        :class:`~meerkat_meta.identities.IdentityRefused` for an operation
        that ended refused, as a value, not raised), or
        :class:`~meerkat_meta.identities.IdentityOperationUnknown`: nothing
        committed under it and no decision is held, so asking the change
        commits it at most once. The SDK does not poll: call this when you
        want the state.
        """
        params = _operation_ref(request_id, operation_id)
        raw = await self._runtime._rpc("meta/identity/operation", params)
        if isinstance(raw, dict) and raw.get("outcome") == IdentityOperationUnknown.outcome:
            named = raw.get("operation_id")
            if not isinstance(named, str):
                raise ContractMismatchError("an unknown operation has no operation_id")
            return IdentityOperationUnknown(operation_id=named)
        return identity_outcome_from_dict(raw)

    async def directory(
        self, *, query: str | None = None, after: str | None = None
    ) -> AgentDirectoryPage:
        """One page of what may be named in a create or an update: the
        mob's profiles, and the agents that may be listed as peers, each
        with the verdict the host's rules give it. ``query`` keeps entries
        whose name or display name contains it; ``after`` is the previous
        page's ``next``. Never wakes an agent."""
        params: dict[str, Any] = {}
        if query is not None:
            params["query"] = query
        if after is not None:
            params["after"] = after
        return AgentDirectoryPage.from_dict(
            await self._runtime._rpc("meta/identity/directory", params)
        )

    async def plan(self, change: str, request: IdentityChangeRequest) -> IdentityChangePlan:
        """The outcome and the rendering a change would get; nothing is
        held and nothing is written.

        ``change`` is ``create`` (with a
        :class:`~meerkat_meta.identities.CreateAgents`), ``update`` (an
        :class:`~meerkat_meta.identities.UpdateAgent`), or ``archive``,
        ``unarchive``, ``remove`` or ``adopt`` (an
        :class:`~meerkat_meta.identities.AgentRef`). A change the host's
        rules deny is refused, not planned.
        """
        params = _plan_params(change, request)
        return IdentityChangePlan.from_dict(
            await self._runtime._rpc("meta/identity/plan", params)
        )

    async def tools(
        self, name: str | None = None, *, profile: str | None = None
    ) -> AgentToolsPage:
        """The tools of one agent, or of a profile alone: every tool family
        with what is stored for it, what the agent's next build mounts, what
        its member has mounted now and whether that can be used, and each
        family's tools (``entries``) with what the profile gives, what the
        agent's record adds, and whether the caller may add a tool or hand
        it back (:class:`~meerkat_meta.identities.AgentToolsPage`).

        Name the agent (``name``), a profile of the mob alone (``profile``:
        what a new agent of it would get), or both (the agent as it would
        stand on that profile). Refused ``identity_unknown`` for a name no
        agent holds and ``profile_unknown`` for a profile the mob lacks. It
        wakes no agent, builds nothing and writes nothing.

        This is a read. The SDK sends no choice of tools: :meth:`create`
        and :meth:`update` never name an agent's stored tools, so an update
        leaves them as they are.
        """
        params = _tools_read_params(name, profile)
        return AgentToolsPage.from_dict(
            await self._runtime._rpc("meta/identity/tools", params)
        )

    async def launch_preview(self) -> LaunchPreview:
        """What the next start of the mob would do with each of its agents,
        read without starting anything
        (:class:`~meerkat_meta.identities.LaunchPreview`).

        The preview promises nothing about a later start, which decides
        again on the state it finds. It previews the roster this launch was
        given (the call takes no roster) over the mob as it is stored, and
        names the agents that roster lists only: a stored agent the roster
        no longer lists is not in it. For each agent it says whether the
        start would ``create`` it, ``keep`` it or ``change_role``, or that
        the start would refuse it or cannot tell yet, with the reason; and
        whether its session looks ``resumable``, ``fresh``, ``unrestorable``
        or ``unknown_until_launch``, with the reason.

        A mob that is stopped is previewed as after its resume and stays
        stopped. A candidate launch
        (``mob_composition.authority = "candidate"``) answers it too, which
        is how a host reads what an authoritative launch of the same roster
        would do before it starts one. It wakes no agent, builds nothing and
        writes nothing.
        """
        return LaunchPreview.from_dict(
            await self._runtime._rpc("meta/identity/launch_preview", {})
        )


class MetaRuntime:
    """Running Meta runtime instance.

    Supports both context-manager and explicit lifecycle patterns::

        # Context manager
        async with await Meta.builder().mob("mob.toml").build() as rt:
            handle = rt.mob_handle()
            status = await handle.status()

        # Explicit lifecycle
        rt = await Meta.builder().mob("mob.toml").build()
        await rt.connect()
        ...
        await rt.shutdown()
    """

    def __init__(self, config: Any, transport: PersistentTransport | None = None):
        self._config = config
        self._transport = transport
        # A transport given here is the host's: when the configuration names
        # a gateway, connect() starts and initializes it instead of spawning
        # one (see ``_make_gateway_transport``).
        self._injected_transport = transport
        # What is known of the current start's meta/init, for the record a
        # failed start hands an adopted gateway transport.
        self._init_outcome = "not_sent"
        self._running = False
        # The gateway child this runtime bootstrapped, kept for observation
        # after shutdown or a failed bootstrap detaches ``_transport``.
        self._gateway_lifetime: Any = None
        self._dispatcher = CallbackDispatcher()
        # Schedule-fire handlers the builder was given, in place before any
        # connect: a schedule that is due when the gateway starts fires while
        # the first init is still settling. ``on_schedule_fire`` on this
        # runtime replaces or adds afterwards. Any mapping is taken; a config
        # that carries none, or something else under that name, registers
        # nothing.
        builder_handlers = getattr(config, "schedule_fire_handlers", None)
        if isinstance(builder_handlers, Mapping):
            for name, handler in builder_handlers.items():
                self._dispatcher.register_schedule_fire_handler(name, handler)
        self._rust_http_base: str | None = None
        self._rust_http_public_base: str | None = None
        self._lifecycle_lock = asyncio.Lock()
        self._shutdown_task: asyncio.Task[None] | None = None
        # Set while a stop of ``_transport`` was requested and has not
        # succeeded: RPC admission is closed, and the runtime keeps that
        # transport (and its live child) until a stop succeeds.
        self._stop_pending = False
        # The gateway transport this runtime last bootstrapped, for its
        # termination record after a stop released ``_transport``.
        self._last_gateway_transport: PersistentTransport | None = None
        self.jobs = JobsHandle(self)
        self.monitors = MonitorsHandle(self)
        #: Long-term agents from host code (``meta/identity/*``).
        self.identities = IdentitiesHandle(self)

    async def __aenter__(self) -> MetaRuntime:
        if not self._running:
            await self.connect()
        return self

    async def __aexit__(self, exc_type: Any, exc_val: Any, exc_tb: Any) -> None:
        await self.shutdown()

    @classmethod
    async def _create(cls, config: Any) -> MetaRuntime:
        runtime = cls(config)
        await runtime.connect()
        return runtime

    async def connect(self) -> None:
        """Explicitly connect to the runtime. Idempotent.

        A gateway transport whose earlier stop did not succeed is stopped
        again first, on the same child; while that stop fails, ``connect()``
        raises its error and starts no other gateway.

        A startup that fails stops its gateway transport. When that stop
        fails, ``GatewayStartupCleanupError`` carries the exact startup error
        and stop failure and this runtime's cleanup. A startup that is
        cancelled or interrupted (``asyncio.CancelledError``, a group holding
        one, ``KeyboardInterrupt``), or a caller cancelled while the stop
        runs, is not wrapped: while the stop has not succeeded, the exception
        that propagates (the same object, with its type and chain) carries
        ``gateway_cleanup``, this runtime's ``GatewayCleanup``, whose
        ``shutdown()`` joins a stop still running or retries a failed one and
        never starts a gateway. An exception that refuses the attribute
        propagates unchanged without it, and the refusal is logged. Under ``asyncio.timeout()`` or
        ``asyncio.wait_for()``, that exact exception is the ``__cause__`` of
        the ``TimeoutError`` on Python 3.11 and later; on 3.10, ``wait_for``
        raises from a fresh ``CancelledError`` whose ``__context__`` is it.
        Keep the cleanup from the first exception you observe: awaiting an
        already cancelled task again can raise a fresh ``CancelledError``
        without it, and a wrapper that drops the chain drops it too. A
        startup whose stop succeeded propagates its exception without it.
        """
        async with self._lifecycle_lock:
            shutdown_task = self._shutdown_task
            if shutdown_task is not None:
                try:
                    await asyncio.shield(shutdown_task)
                finally:
                    if shutdown_task.done() and self._shutdown_task is shutdown_task:
                        self._shutdown_task = None
            if self._running:
                return
            # A retained transport whose stop has not succeeded settles first,
            # on that same owner: no second gateway child starts beside a live
            # one, and no replacement transport is made until it does.
            await self._settle_retained_transport()
            await self._bootstrap()

    def _schedule_transport_stop(
        self, transport: PersistentTransport
    ) -> asyncio.Task[None]:
        # RPC admission closes at once. The runtime keeps ``transport`` until
        # this stop succeeds, so a failed stop is rejoined on that transport.
        self._stop_pending = True
        stop_task = asyncio.create_task(asyncio.to_thread(transport.stop))
        self._shutdown_task = stop_task

        def settle_shutdown_task(done: asyncio.Task[None]) -> None:
            if self._shutdown_task is done:
                self._shutdown_task = None
            if done.cancelled() or done.exception() is not None:
                return
            if self._transport is transport:
                self._transport = None
                self._stop_pending = False

        stop_task.add_done_callback(settle_shutdown_task)
        return stop_task

    async def _settle_retained_transport(self) -> None:
        """Rejoin the stop of a retained transport, under the lifecycle lock."""
        transport = self._transport
        if transport is not None and getattr(self, "_stop_pending", False):
            await asyncio.shield(self._schedule_transport_stop(transport))

    async def _cleanup_failed_bootstrap(
        self, transport: PersistentTransport, startup_error: BaseException
    ) -> None:
        """Stop a transport that failed before becoming usable.

        The runtime keeps the transport until a stop succeeds, and the stop
        task remains runtime-owned if the caller is cancelled: a later
        ``connect()`` settles it before it starts a replacement gateway. A
        failed stop raises ``GatewayStartupCleanupError`` with the exact
        startup error and the exact stop failure, which can be any exception,
        a group included. A cancelled or interrupted startup keeps its own
        exception, unchanged; while the stop has not succeeded, the exception
        that propagates carries this runtime's cleanup as ``gateway_cleanup``.
        connect() settled any earlier stop before it bootstrapped, so this
        stop is the only one in flight.

        An ``AdoptedGatewayTransport`` that took its child first records the
        failure as its ``start_failure``, with what is known of ``meta/init``,
        before any await: its stop then requests the host's retirement and
        observes the child on the same runtime-owned task, whether or not the
        caller is still waiting. A refusal before the hand-off records
        nothing: the host keeps the child.
        """
        self._running = False
        self._rust_http_base = None
        self._rust_http_public_base = None

        if isinstance(transport, AdoptedGatewayTransport) and transport._handed_over:
            transport._record_start_failure(
                GatewayStartFailure(
                    error=startup_error,
                    init_outcome=getattr(self, "_init_outcome", "not_sent"),
                )
            )
        stop_task = self._schedule_transport_stop(transport)
        try:
            await asyncio.shield(stop_task)
        except BaseException as observed:
            cleanup_error = _stop_failure(stop_task)
            if observed is not cleanup_error:
                # This caller was cancelled, or the stop task itself was: no
                # stop failure is made up, and the cancellation propagates.
                # Unless the stop already succeeded, it carries this
                # runtime's cleanup, and the stop's own failure, now or once
                # it comes, is reported rather than lost with this caller.
                if not _stop_succeeded(stop_task):
                    _attach_gateway_cleanup(observed, _RuntimeGatewayCleanup(self))
                    if stop_task.done():
                        _log_unobserved_stop_failure(stop_task)
                    else:
                        stop_task.add_done_callback(_log_unobserved_stop_failure)
                raise
            if not isinstance(startup_error, Exception):
                # A cancelled or interrupted startup stays exactly that; the
                # runtime keeps the transport, and its cleanup travels with
                # the startup exception, as no runtime may be returned.
                _attach_gateway_cleanup(startup_error, _RuntimeGatewayCleanup(self))
                _log.error(
                    "gateway cleanup failed after an interrupted bootstrap",
                    exc_info=cleanup_error,
                )
                return
            # Every failed stop keeps the transport with this runtime, so its
            # cleanup travels with the failure: no runtime may be returned. A
            # failure is not proof the process still runs; the stop's record
            # tells what it observed.
            raise GatewayStartupCleanupError(
                startup_error, cleanup_error, _RuntimeGatewayCleanup(self)
            ) from startup_error
        finally:
            if stop_task.done() and self._shutdown_task is stop_task:
                self._shutdown_task = None

    def on_schedule_fire(self, name: str, handler: Any) -> None:
        """Register the handler for a named host runnable.

        Pairs with ``MetaBuilder.host_runnables([...])``: when a durable
        schedule with a ``host_runnable`` target of that name fires, the
        gateway sends ``callback/schedule_fire`` and this handler runs with
        the occurrence dict (``schedule_id``, ``occurrence_id``, ``due_at``,
        optional ``payload``). Sync or async; raising fails the occurrence
        attempt in the durable schedule store.

        A persistent store can already hold a schedule for the name that is
        due: the gateway can then fire it during the start, before
        :meth:`connect` returns. A handler registered on this runtime before
        ``connect()`` is in place for that fire; one registered after it can
        come too late. A runtime that ``MetaBuilder.build()`` returns is
        already connected, so a program that uses ``build()`` gives such a
        handler to the builder (``MetaBuilder.on_schedule_fire``), which
        installs it before the first connect. A fire that finds no handler
        fails that occurrence.
        """
        self._dispatcher.register_schedule_fire_handler(name, handler)

    def _session_builder_to_register(self) -> SessionAgentBuilder | None:
        """Return the configured session builder, refusing a non-conforming one.

        ``meta/init`` carries ``has_session_builder``, which makes the gateway
        call back into this process for every build. An object that cannot
        answer ``build_agent`` (a bare function, a partial, a misnamed method)
        used to be skipped here in silence while that flag was still sent, so
        the first spawn failed later with "no SessionAgentBuilder registered".
        Refuse it typed, before any gateway starts.
        """
        builder = self._config.session_builder
        if builder is None:
            return None
        if not isinstance(builder, SessionAgentBuilder):
            raise TypeError(
                "session_service() requires a SessionAgentBuilder: an object with "
                "an async build_agent(options) method; got "
                f"{type(builder).__name__}"
            )
        return builder

    def _make_gateway_transport(self) -> PersistentTransport:
        """Compose one gateway transport before any public init request.

        The host transport configured with ``MetaBuilder.gateway_transport()``
        (a transport, or a factory called once per connect), else the
        transport given to the constructor, else a stock
        ``PersistentTransport`` that spawns ``gateway_bin``. A constructor
        transport is used when a gateway is configured, and an
        ``AdoptedGatewayTransport`` given there is used even without one. A
        host transport is used as it is and never replaced by a spawned
        child, even when ``gateway_bin`` is set. It must be a
        ``PersistentTransport``, such as an ``AdoptedGatewayTransport`` over a
        child the host started, that was never started or stopped: one serves
        one connect. Both a configured and a constructor transport raise
        ``GatewayTransportConflictError``. Every refusal comes before
        anything is handed to the transport.

        Application-owned subclasses may carry private local startup channels
        (``inherited_fds``, ``extra_args``, ``env``). The returned transport
        must finish its own trusted bootstrap in start(). Remote RPC and model
        parameters never select this native factory.
        """
        configured = getattr(self._config, "gateway_transport", None)
        injected = getattr(self, "_injected_transport", None)
        if configured is not None and injected is not None:
            raise GatewayTransportConflictError(
                "a transport given to MetaRuntime() and a gateway_transport() are "
                "two host transports for one gateway; configure one"
            )
        if configured is not None:
            if isinstance(configured, PersistentTransport):
                return _fresh_host_transport(configured)
            return _fresh_host_transport(configured())
        if injected is not None:
            return _fresh_host_transport(injected)
        assert self._config.gateway_bin is not None
        return PersistentTransport(self._config.gateway_bin)

    def _gateway_configured(self) -> bool:
        """Whether connect() runs a gateway: a binary or a host transport.

        An ``AdoptedGatewayTransport`` given to the constructor counts too:
        its child is started and initialized, never left to a first request.
        """
        return (
            bool(self._config.gateway_bin)
            or getattr(self._config, "gateway_transport", None) is not None
            or isinstance(
                getattr(self, "_injected_transport", None), AdoptedGatewayTransport
            )
        )

    async def _bootstrap(self) -> None:
        # Resolve the builder before anything is spawned: a refusal here costs
        # nothing to clean up.
        session_builder = self._session_builder_to_register()
        # The same for an init progress observer a config was given directly.
        checked_init_progress_handler(getattr(self._config, "init_progress_handler", None))
        if self._gateway_configured():
            transport = self._make_gateway_transport()
            self._transport = transport
            self._last_gateway_transport = transport
            self._rust_http_base = None
            self._rust_http_public_base = None
            self._init_outcome = "not_sent"
            try:
                # Detached host work reports asynchronously through ordinary
                # gateway RPC after the short callback/job/start response.
                self._dispatcher.register_job_rpc(self._rpc)
                if self._config.job_credential_resolver is not None:
                    self._dispatcher.register_job_credential_resolver(
                        self._config.job_credential_resolver
                    )
                # Register builder FIRST - init may trigger callback/build_agent
                if session_builder is not None:
                    self._dispatcher.register_builder(session_builder)
                if self._config.error_callback is not None:
                    self._dispatcher.register_error_callback(self._config.error_callback)
                # Register identity-first providers before transport start —
                # restore_flow during init may trigger provider callbacks.
                if self._config.roster_provider is not None:
                    self._dispatcher.register_roster_provider(self._config.roster_provider)
                if self._config.topology_provider is not None:
                    self._dispatcher.register_topology_provider(
                        self._config.topology_provider
                    )
                if self._config.agent_customizer is not None:
                    self._dispatcher.register_agent_customizer(
                        self._config.agent_customizer
                    )
                transport.set_callback_handler(self._dispatcher.handle_callback)
                transport.start()
                self._gateway_lifetime = getattr(transport, "_lifetime", None)
                if not transport.is_running():
                    if isinstance(transport, AdoptedGatewayTransport):
                        raise TransportError("the adopted gateway child did not start")
                    raise TransportError(
                        f"gateway binary failed to start: {self._config.gateway_bin}"
                    )
                try:
                    init_result = await self._run_init(transport)
                    if isinstance(init_result, dict):
                        self._rust_http_base = init_result.get("http_base_url")
                        public_base = init_result.get("http_public_base_url")
                        self._rust_http_public_base = (
                            public_base
                            if isinstance(public_base, str) and public_base
                            else None
                        )
                        if not self._rust_http_base:
                            _log.warning(
                                "meta/init did not return http_base_url — "
                                "SSE event streaming unavailable"
                            )
                except Exception as init_err:
                    # A structured JSON-RPC error response is authoritative
                    # even though the gateway exits right after writing it
                    # (fail-closed init refusals such as the typed
                    # StorageResolutionError do exactly that): re-raise it
                    # typed instead of reporting a transport failure. An
                    # unknown outcome is already typed and must not be
                    # mistaken for a refusal or a plain transport failure.
                    if isinstance(init_err, (RpcError, InitOutcomeUnknownError)):
                        raise
                    if not transport.is_running():
                        raise TransportError(
                            f"gateway process died during bootstrap: {init_err}"
                        ) from init_err
                    raise TransportError(
                        f"meta/init failed: {init_err}"
                    ) from init_err
                # A gateway that does not read how much the event log keeps
                # took the declaration and ignored it: the launch is refused,
                # and the gateway stopped, before anything runs on a log with
                # no bound.
                await self._require_event_log_retention()
            except BaseException as startup_error:
                await self._cleanup_failed_bootstrap(transport, startup_error)
                raise
        elif session_builder is not None:
            self._dispatcher.register_builder(session_builder)
        else:
            _log.warning(
                "Meta runtime started without gateway or session builder — "
                "RPC calls will fail with NotConnectedError"
            )
        self._running = True

    async def _run_init(self, transport: PersistentTransport) -> Any:
        """Run ``meta/init`` as accepted-then-settled (#550).

        The init id is generated and its watch registered before the request
        is written. A gateway that supports the protocol answers ``accepted``
        at once; readiness comes only from the correlated ``ready``
        settlement, and a ``failed`` settlement raises the typed error with
        ``data["durable_effects"]``. An older gateway answers once with the
        final result, which is used as before. Losing the answer, the reader
        or the gateway after the request was written raises
        ``InitOutcomeUnknownError``: the gateway may have changed native
        state, so it is never reported as a refusal.
        """
        init_id = f"init-{uuid.uuid4()}"
        params = self._build_init_params()
        params["init_protocol"] = INIT_PROTOCOL_ACCEPTED_THEN_SETTLED
        params["init_id"] = init_id
        watch = transport.open_init_watch(init_id)
        try:
            # The observer is attached to the watch the transport returned,
            # before the request is written: no phase can precede it.
            progress_handler = getattr(self._config, "init_progress_handler", None)
            if progress_handler is not None:
                watch.observe_progress(progress_handler)
            return await self._init_with_watch(transport, watch, params)
        finally:
            transport.close_init_watch(watch)

    async def _init_with_watch(
        self,
        transport: PersistentTransport,
        watch: InitWatch,
        params: dict[str, Any],
    ) -> Any:
        init_id = watch.init_id
        rid = _next_request_id("meta/init")
        request = _rpc_request(rid, "meta/init", params)
        # From here the gateway may receive the request: until an answer says
        # otherwise, the init's outcome is unknown.
        self._init_outcome = "unknown"
        try:
            response = await transport.send_async(
                request, timeout=self._config.gateway_init_timeout
            )
        except TransportReaderFailedError as exc:
            raise InitOutcomeUnknownError(init_id, watch.last_phase, str(exc)) from exc
        except RuntimeError as exc:
            # The response wait ran out after the request was written: the
            # acceptance (or an older gateway's final answer) never came.
            raise InitOutcomeUnknownError(
                init_id, watch.last_phase, f"no answer to meta/init: {exc}"
            ) from exc
        if "error" in response:
            # Refused before acceptance (or by an older gateway): typed, and
            # nothing past the pre-durable gates ran.
            self._init_outcome = "refused"
            raise _rpc_error_from_payload(
                response["error"], request_id=rid, method="meta/init"
            )
        result = response.get("result")
        if not (isinstance(result, dict) and result.get("init_state") == "accepted"):
            # An older gateway: its single response is the final init result.
            self._init_outcome = "ready"
            return result
        if result.get("init_id") != init_id:
            raise InitOutcomeUnknownError(
                init_id,
                watch.last_phase,
                f"the gateway accepted a different init_id ({result.get('init_id')!r})",
            )
        try:
            settled = await watch.settlement(self._config.init_deadline)
        except TransportReaderFailedError as exc:
            raise InitOutcomeUnknownError(init_id, watch.last_phase, str(exc)) from exc
        except asyncio.TimeoutError as exc:
            raise InitOutcomeUnknownError(
                init_id,
                watch.last_phase,
                f"the init deadline of {self._config.init_deadline}s ran out before init settled",
            ) from exc
        outcome = settled.get("outcome")
        if outcome == "ready":
            self._init_outcome = "ready"
            return {
                key: value
                for key, value in settled.items()
                if key not in ("init_id", "outcome")
            }
        if outcome == "failed":
            self._init_outcome = "failed"
            # The gateway exits now, with no answer to a shutdown request:
            # the stop that follows must not make one, or its failure would
            # be raised in place of this refusal.
            transport.init_settled_failed()
            data = settled.get("data")
            error_data = dict(data) if isinstance(data, dict) else {}
            if data is not None and not isinstance(data, dict):
                error_data["detail"] = data
            error_data["durable_effects"] = settled.get("durable_effects", "possible")
            raise _rpc_error_from_payload(
                {
                    "code": settled.get("code", -32603),
                    "message": settled.get("message", "meta/init failed"),
                    "data": error_data,
                },
                request_id=rid,
                method="meta/init",
            )
        raise InitOutcomeUnknownError(
            init_id,
            watch.last_phase,
            f"unrecognized meta/init settlement outcome {outcome!r}",
        )

    def _build_init_params(self) -> dict[str, Any]:
        """Build init params dict from builder config for meta/init RPC."""
        params: dict[str, Any] = {}
        if self._config.prepared_application_bundle is not None:
            import base64

            params["prepared_application"] = {
                "bundle_base64": base64.b64encode(
                    self._config.prepared_application_bundle
                ).decode("ascii"),
                "digest": self._config.prepared_application_digest,
            }
        elif self._config.mob_config_inline:
            params["mob_config"] = self._config.mob_config_inline
        elif self._config.mob_config_path:
            with open(self._config.mob_config_path) as f:
                params["mob_config"] = f.read()
        if self._config.modules:
            params["modules"] = self._config.modules
        params["has_session_builder"] = bool(self._config.session_builder)
        runtime_options: dict[str, Any] = {}
        if self._config.gating_config_path is not None:
            runtime_options["gating_config_path"] = self._config.gating_config_path
        if self._config.access_config_path is not None:
            runtime_options["access_config_path"] = self._config.access_config_path
        if self._config.meerkat_config_path:
            runtime_options["meerkat_config_path"] = self._config.meerkat_config_path
        if self._config.member_comms_address:
            runtime_options["member_comms_address"] = self._config.member_comms_address
        if self._config.provider_credentials_root:
            runtime_options["provider_credentials_root"] = self._config.provider_credentials_root
        if self._config.session_identity_config_root:
            runtime_options["session_identity_config_root"] = (
                self._config.session_identity_config_root
            )
        if self._config.native_realm is not None:
            runtime_options["native_realm"] = self._config.native_realm.to_wire()
        if self._config.member_auth_binding is not None:
            runtime_options["member_auth_binding"] = self._config.member_auth_binding.to_wire()
        if self._config.workgraph_enabled is not None:
            runtime_options["workgraph"] = self._config.workgraph_enabled
        if self._config.mob_announcements is not None:
            runtime_options["mob_announcements"] = dict(self._config.mob_announcements)
        if self._config.fork_instruction_policy is not None:
            runtime_options["fork_instruction_policy"] = self._config.fork_instruction_policy
        if self._config.decision_ingresses is not None:
            runtime_options["decisions"] = {
                "ingresses": [dict(entry) for entry in self._config.decision_ingresses]
            }
        if self._config.identity_creation is not None:
            runtime_options["identity_creation"] = copy.deepcopy(
                self._config.identity_creation
            )
        if self._config.routing_config_path:
            runtime_options["routing_config_path"] = self._config.routing_config_path
        if self._config.host_runnables:
            runtime_options["host_runnables"] = list(self._config.host_runnables)
        if self._config.installed_artifacts is not None:
            runtime_options["installed_artifacts"] = [
                artifact.to_wire() for artifact in self._config.installed_artifacts
            ]
        if self._config.memory_config:
            runtime_options["memory_config"] = _serialize_config(self._config.memory_config)
        if self._config.agent_memory_config is not None:
            runtime_options["agent_memory"] = _serialize_config(
                self._config.agent_memory_config
            )
        if self._config.auth_config:
            runtime_options["auth_config"] = _serialize_config(self._config.auth_config)
        if self._config.event_log:
            runtime_options["event_log"] = _serialize_config(self._config.event_log)
        if self._config.runtime_store:
            runtime_options["runtime_store"] = _serialize_config(
                self._config.runtime_store
            )
        if self._config.console_read_only is not None:
            runtime_options["console_read_only"] = self._config.console_read_only
        if self._config.console_list_nested_mobs is not None:
            runtime_options["console_list_nested_mobs"] = (
                self._config.console_list_nested_mobs
            )
        if self._config.console_mcp is not None:
            runtime_options["console_mcp"] = self._config.console_mcp
        if self._config.console_log_retention_ms is not None:
            runtime_options["console_log"] = {
                "retention_ms": self._config.console_log_retention_ms
            }
        if self._config.console_fetch_timeout_ms is not None:
            runtime_options["console_fetch_timeout_ms"] = (
                self._config.console_fetch_timeout_ms
            )
        if self._config.console_require_app_auth is not None:
            runtime_options["console_require_app_auth"] = (
                self._config.console_require_app_auth
            )
        if self._config.console_config_path:
            runtime_options["console_config_path"] = self._config.console_config_path
        if self._config.console_allowed_origins:
            runtime_options["console_allowed_origins"] = list(
                self._config.console_allowed_origins
            )
        if self._config.http_listen:
            runtime_options["http_listen"] = self._config.http_listen
        if self._config.http_public_base_url:
            runtime_options["http_public_base_url"] = self._config.http_public_base_url
        if self._config.allow_remote is not None:
            runtime_options["allow_remote"] = self._config.allow_remote
        if self._config.implicit_delegate_idle_retire_configured:
            runtime_options["implicit_delegate_idle_retire_secs"] = (
                self._config.implicit_delegate_idle_retire_secs
            )
        if self._config.max_sessions is not None:
            runtime_options["max_sessions"] = self._config.max_sessions
        if self._config.identity_bootstrap_mode is not None:
            runtime_options["identity_bootstrap_mode"] = (
                self._config.identity_bootstrap_mode.to_dict()
            )
        if self._config.member_restore is not None:
            runtime_options["member_restore"] = self._config.member_restore
        if self._config.experimental_live_config is not None:
            runtime_options["experimental_live"] = (
                self._config.experimental_live_config.to_dict()
            )
        if self._config.openai_live_config is not None:
            runtime_options["openai_live"] = self._config.openai_live_config.to_dict(
                webrtc_camera=self._config.openai_live_webrtc_camera
            )
            policy = self._config.openai_live_playback_policy
            if policy != "caller_confirmed_snapshots":
                runtime_options["openai_live"]["playback_policy"] = policy
        if self._config.console_voice_config is not None:
            runtime_options["console_voice"] = self._config.console_voice_config.to_console_dict(
                webrtc_camera=self._config.console_voice_webrtc_camera,
                instant_connect=self._config.console_voice_instant_connect,
                external_live_session_instructions=(
                    self._config.console_voice_external_live_session_instructions
                ),
            )
        if self._config.declare_spec_update_expected_revision is not None:
            runtime_options["mob_composition"] = {"authority": "authoritative"}
            runtime_options["declare_spec_update"] = {
                "expected_revision": (
                    self._config.declare_spec_update_expected_revision
                )
            }
        params["runtime_options"] = runtime_options
        if self._config.persistent_state:
            params["persistent_state"] = self._config.persistent_state
        if self._config.shutdown_in_flight_drain_ms is not None:
            params["shutdown_in_flight_drain_ms"] = (
                self._config.shutdown_in_flight_drain_ms
            )
        # Identity-first provider flags
        if self._config.roster_provider is not None:
            params["has_roster_provider"] = True
        if self._config.role_migrations:
            params["role_migrations"] = [
                dict(declaration) for declaration in self._config.role_migrations
            ]
        if self._config.application_tool_policies:
            # Canonical bytes travel verbatim as strings; see the builder docstring.
            params["application_tool_policies"] = list(
                self._config.application_tool_policies
            )
        if self._config.child_application_tool_policy is not None:
            params["child_application_tool_policy"] = dict(
                self._config.child_application_tool_policy
            )
        if self._config.topology_provider is not None:
            params["has_topology_provider"] = True
        if self._config.agent_customizer is not None:
            params["has_agent_customizer"] = True
        return params

    def _rpc_admission_closed(self) -> bool:
        # A transport kept only until its stop succeeds takes no requests.
        return self._transport is None or getattr(self, "_stop_pending", False)

    def _rpc_sync(self, method: str, params: dict[str, Any] | None = None) -> Any:
        if self._rpc_admission_closed():
            raise NotConnectedError("runtime not started — no transport available")
        rid = _next_request_id(method)
        response = self._transport.send_sync(_rpc_request(rid, method, params))
        if "error" in response:
            raise _rpc_error_from_payload(response["error"], request_id=rid, method=method)
        return response.get("result")

    async def _rpc(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        *,
        transport_timeout: float | None = None,
        origin_call: _instruction_origin.Call | None = None,
    ) -> Any:
        if self._rpc_admission_closed():
            raise NotConnectedError("runtime not started — no transport available")
        rid = _next_request_id(method)
        request = _rpc_request(rid, method, params)
        if origin_call is not None:
            return await origin_call.send(
                self._transport, self._dispatcher._instruction_origins, request
            )
        if transport_timeout is None:
            response = await self._transport.send_async(request)
        else:
            response = await self._transport.send_async(
                request,
                timeout=transport_timeout,
            )
        if "error" in response:
            raise _rpc_error_from_payload(response["error"], request_id=rid, method=method)
        return response.get("result")

    @property
    def rust_http_base_url(self) -> str | None:
        return self._rust_http_base

    def files(self, *, bearer_token: str, timeout: float = 180.0) -> FileClient:
        """File transfers on the launch mob using an explicit Console bearer."""
        base = self.rust_http_base_url
        if not base:
            raise NotConnectedError("file transfers require the gateway HTTP base URL")
        return FileClient(base, bearer_token=bearer_token, timeout=timeout)

    @property
    def rust_http_public_base_url(self) -> str | None:
        """Base URL for clients that reach the gateway through a proxy.

        The ``http_public_base_url`` the launch advertised (see
        ``MetaBuilder.http_public_base_url``), falling back to
        ``rust_http_base_url`` when none was declared. The SDK's own SSE,
        multipart and console RPC calls keep using ``rust_http_base_url``:
        a gateway this process spawned shares its network namespace, so the
        same-host form is the one that answers. For a gateway child the host
        started (``AdoptedGatewayTransport``), the host keeps that address
        reachable from this process.
        """
        return self._rust_http_public_base or self._rust_http_base

    @property
    def console_mcp_url(self) -> str | None:
        """The address of the Console's MCP door, ``POST /console/mcp``.

        ``rust_http_public_base_url`` with the door's path: the address an
        MCP client outside this process is given. ``None`` before a gateway
        is started. A gateway serves the door only when its launch asked
        for it (``MetaBuilder.console_mcp``); whether this one does is its
        ``console_mcp`` feature capability
        (:func:`meerkat_meta.supports_console_mcp`).
        """
        base = self.rust_http_public_base_url
        return f"{base.rstrip('/')}/console/mcp" if base else None

    def set_rust_http_base(self, url: str) -> None:
        self._rust_http_base = url

    async def _feature_capabilities(self) -> frozenset[str]:
        """The feature capabilities of the gateway behind the current
        transport, read once per started transport.

        A gateway process does not change what it serves, so its answer is
        kept for as long as its transport is the runtime's; a transport
        started later is asked again. This is the gateway's build, not a
        fact of any mob.
        """
        transport = self._transport
        kept = getattr(self, "_feature_capabilities_read", None)
        if kept is not None and kept[0] is transport:
            return kept[1]
        raw = await self._rpc("meta/capabilities")
        features = raw.get("feature_capabilities") if isinstance(raw, dict) else None
        read = (
            frozenset(feature for feature in features if isinstance(feature, str))
            if isinstance(features, list)
            else frozenset()
        )
        self._feature_capabilities_read = (transport, read)
        return read

    async def _require_feature(self, capability: str, *, method: str, without: str) -> None:
        """Refuse ``method``, typed, on a gateway that does not advertise
        ``capability``; ``without`` says what such a gateway would do."""
        if capability not in await self._feature_capabilities():
            raise CapabilityUnavailableError(
                f"capability {capability} is not available: {without}",
                method=method,
                data={"capability": capability},
            )

    async def _require_event_log_retention(self) -> None:
        """Refuse a launch that declared how much its event log keeps on a
        gateway that does not read the declaration.

        ``max_events``, ``max_bytes`` and ``unbounded`` are read by a gateway
        that lists the ``event_log_retention`` feature capability. An earlier
        gateway takes the declaration, ignores those keys and keeps every
        event: the caller asked for a bound and would have none. The
        capability can only be read once ``meta/init`` has settled, so the
        refusal comes after the gateway started; the caller's start fails
        with :class:`CapabilityUnavailableError` and the gateway is stopped.
        """
        if not self._config.event_log:
            return
        declared = _serialize_config(self._config.event_log)
        if not isinstance(declared, dict):
            return
        named = [key for key in _EVENT_LOG_RETENTION_KEYS if key in declared]
        if not named:
            return
        await self._require_feature(
            EVENT_LOG_RETENTION,
            method="meta/init",
            without=(
                "this gateway does not read "
                + ", ".join(named)
                + " in the event log declaration and would keep every event"
            ),
        )

    def mob_handle(self) -> MobHandle:
        """The handle of the mob the launch names. Its requests name no mob."""
        return MobHandle(self)

    def mob(self, mob_id: str) -> MobHandle:
        """The handle of the mob of this host with the id ``mob_id``.

        The same :class:`MobHandle` as :meth:`mob_handle` returns, for a mob
        named by its id: every call it makes carries ``mob_id``. Obtaining it
        sends nothing and loads nothing, and nothing says here whether the
        host has such a mob: a call on a mob the host does not have raises
        :class:`RpcError` (``-32602``, data ``kind`` ``foreign_mob_target``).
        :attr:`mobs` lists and creates the mobs of the host.

        The gateway must advertise the ``mob_addressing`` feature capability:
        an earlier gateway ignores ``mob_id`` and answers for its own mob, so
        without the capability every call of the handle raises
        :class:`CapabilityUnavailableError` and sends nothing. The capability
        is read once per started gateway.
        """
        if not isinstance(mob_id, str):
            raise TypeError("mob_id must be a string")
        return MobHandle(_MobView(self, mob_id))

    @property
    def mobs(self) -> MobsHandle:
        """The mobs of this host: ``create``, ``list``, ``get``,
        ``lifecycle``, ``redefine``, ``destroy``."""
        return MobsHandle(self)

    def on_decision_notice(self, handler: Callable[[dict[str, Any]], Any]) -> None:
        """Receive each ``meta/decisions/notice`` the stdio gateway writes
        for an open durable decision: once when the gateway's runtime opens
        it, or once when the connection starts for a decision already open,
        and once at the host's first list of it. A question set a member
        asked (``kind`` ``ask_user.questions``) arrives this way with no
        list call: read it with :meth:`MobHandle.gating_questions`. That
        read returns it on a launch with a roster only: on a launch without
        one a set the store already holds is still noticed and the read
        returns none, so such a notice is not a readable question.
        ``event`` is ``held`` (nothing of its content shown) or ``presented``
        (shown to the stdio operator at a list, with the rendering). A
        ``held`` notice that arrived before a handler was registered is kept
        (one per decision, the newest 1024 decisions) and handed to the
        handler when it registers; an older one comes again at the host's
        own list, so a host that registers late, never lists and had more
        than 1024 decisions open before can miss the oldest. Register the
        handler from the runtime's running event loop: registered where no
        loop runs, it receives the kept notices only before the next notice
        that arrives. The handler may be a coroutine function."""
        self._dispatcher.register_decision_notice_handler(handler)

    def sse_bridge(self) -> SseBridge:
        return SseBridge(self)

    def asgi(
        self,
        *,
        console: bool = True,
        auth: Any | None = None,
        extra_routes: Any | None = None,
    ) -> AsgiApp:
        return AsgiApp(
            runtime=self,
            console=console,
            auth_config=auth,
            fallback_app=extra_routes,
        )

    async def serve(
        self,
        app: Any = None,
        *,
        host: str = "0.0.0.0",
        port: int = 8080,
    ) -> None:
        if app is None:
            app = self.asgi()
        try:
            import uvicorn
            config = uvicorn.Config(app, host=host, port=port, log_level="info")
            server = uvicorn.Server(config)
            await server.serve()
        except ImportError:
            stop = asyncio.Event()
            import signal
            loop = asyncio.get_running_loop()
            for sig in (signal.SIGINT, signal.SIGTERM):
                loop.add_signal_handler(sig, stop.set)
            await stop.wait()
        finally:
            await self.shutdown()

    # -----------------------------------------------------------------
    # Identity-first runtime APIs (REQ-41)
    # -----------------------------------------------------------------

    def agent(self, identity: str) -> IdentityAgentHandle:
        """Return an identity-scoped agent handle."""
        return IdentityAgentHandle(self, identity)

    async def send(
        self,
        identity: str,
        content: "str | list",
        *,
        track_turn: bool = False,
        expected_spec_digest: str | None = None,
        idempotency_key: str | None = None,
        handling_mode: str | None = None,
        notice: str | None = None,
    ) -> Any:
        """Send conversational content to an addressable identity.

        With ``track_turn=True`` the admitted turn is tracked by ticket: the
        result's ``turn_ticket`` names THIS turn (see :meth:`turn_result`),
        or ``turn_unavailable`` says why it could not be tracked.

        A host that authored ``content`` from the identity's registered row
        (:meth:`registered_spec`) passes that row's ``spec_digest`` as
        ``expected_spec_digest``. The gateway re-checks it against the
        registered row under the identity's lifecycle lock before delivery
        and raises :class:`~meerkat_meta.errors.RegisteredSpecChangedError`,
        with nothing submitted, when the row changed.

        With ``idempotency_key`` the send is keyed: the gateway commits the
        content as a member continuation under the key, which belongs to the
        identity (not a session), and returns a :class:`KeyedSendResult`,
        the continuation's receipt with its current delivery status. A retry
        under the same key never sends twice: it answers the first receipt,
        after a respawn, reset or gateway restart too, and other content
        under the key is refused (``data.kind``
        ``input_idempotency_conflict``). Keys never expire. Follow an
        ``admitted`` status with :meth:`send_status`. A key does not combine
        with ``track_turn`` or ``expected_spec_digest``. A gateway that does
        not advertise ``meta/send_status`` would ignore the key, so the key is
        refused with :class:`CapabilityUnavailableError` before anything is
        sent.

        ``handling_mode`` is ``"queue"`` (the default) or ``"steer"``. With a
        key it is committed with the content: ``"steer"`` delivers it into
        the identity's running turn at its next boundary, or starts a turn
        when the identity is idle, and a replay of the key in another mode is
        refused as other content is. A steer requires a key: an unkeyed send
        queues, so ``"queue"`` there is the default and ``"steer"`` is
        refused before any call. A gateway that does not advertise the
        ``keyed_send_handling_mode`` feature capability would ignore the mode
        and queue, so a keyed steer is refused there with
        :class:`CapabilityUnavailableError` before anything is sent.

        ``notice="urgent"`` makes a keyed send the operator's urgent
        notice: the member's next turn takes it before every other queued
        input and names it, and :meth:`input_facts` reads whether the
        member was told of it and whether the member acknowledged it. A
        notice needs a key and never steers; both are refused before any
        call. The gateway refuses a notice for an identity that is
        externally bound or placed on another host, and commits nothing.
        A gateway that does not advertise ``meta/input_facts`` would
        ignore the notice and send ordinary work, so the notice is
        refused there with :class:`CapabilityUnavailableError` before
        anything is sent.
        """
        from .identity_first_models import KeyedSendResult, SendResult
        if notice is not None:
            if idempotency_key is None:
                raise ValueError("notice needs idempotency_key: an urgent notice is a keyed send")
            if handling_mode == "steer":
                raise ValueError(
                    'notice does not combine with handling_mode "steer": an urgent '
                    "notice is delivered at the member's next turn"
                )
        if idempotency_key is not None and (track_turn or expected_spec_digest is not None):
            combined = "track_turn" if track_turn else "expected_spec_digest"
            raise ValueError(f"idempotency_key does not combine with {combined}")
        if handling_mode is not None:
            if handling_mode not in ("queue", "steer"):
                raise ValueError('handling_mode must be "queue" or "steer"')
            if handling_mode == "steer" and idempotency_key is None:
                raise ValueError(
                    'handling_mode "steer" needs idempotency_key: an unkeyed send queues'
                )
        if isinstance(content, str):
            wire_content = content
        else:
            wire_content = [b.to_dict() for b in content]
        params: dict[str, Any] = {"identity": identity, "content": wire_content}
        if idempotency_key is not None:
            await self._require_keyed_send(
                steer=handling_mode == "steer", notice=notice is not None
            )
            params["idempotency_key"] = idempotency_key
            if handling_mode is not None:
                params["handling_mode"] = handling_mode
            if notice is not None:
                params["notice"] = notice
            raw = await self._rpc("meta/send", params)
            if not isinstance(raw, dict):
                raise ValueError("meta/send returned a non-object keyed result")
            return KeyedSendResult.from_dict(raw)
        if track_turn:
            params["track_turn"] = True
        if expected_spec_digest is not None:
            params["expected_spec_digest"] = expected_spec_digest
        raw = await self._rpc("meta/send", params)
        return SendResult.from_dict(raw) if isinstance(raw, dict) else raw

    async def _require_keyed_send(self, *, steer: bool = False, notice: bool = False) -> None:
        """Refuse a keyed send, typed, on a gateway that does not serve it:
        such a gateway ignores ``idempotency_key`` and would send unkeyed.
        Keyed sends ship with ``meta/send_status``, so its advertisement is
        the gate. A keyed steer also needs the ``keyed_send_handling_mode``
        feature capability: a gateway without it ignores the mode and
        queues. A keyed notice needs ``meta/input_facts``, which ships with
        it: a gateway without it ignores the notice and sends ordinary
        work."""
        raw = await self._rpc("meta/capabilities")
        methods = raw.get("methods") if isinstance(raw, dict) else None
        if not isinstance(methods, list) or "meta/send_status" not in methods:
            raise CapabilityUnavailableError(
                "this gateway does not serve keyed sends: it would ignore "
                "idempotency_key and send unkeyed",
                method="meta/send",
                data={"requires": "meta/send_status"},
            )
        if notice and "meta/input_facts" not in methods:
            raise CapabilityUnavailableError(
                "this gateway does not serve urgent notices: it would ignore "
                "notice and send ordinary work",
                method="meta/send",
                data={"requires": "meta/input_facts"},
            )
        if steer:
            features = raw.get("feature_capabilities") if isinstance(raw, dict) else None
            if not isinstance(features, list) or _KEYED_SEND_HANDLING_MODE not in features:
                raise CapabilityUnavailableError(
                    "this gateway does not serve keyed steers: it would ignore "
                    "handling_mode and queue",
                    method="meta/send",
                    data={"capability": _KEYED_SEND_HANDLING_MODE},
                )

    async def send_status(self, identity: str, session_id: str, input_id: str) -> Any:
        """The state of an input in a session ``identity`` has had
        (``meta/send_status``), as meerkat's ``session/input_status`` reports
        it: follow a keyed send's ``admitted`` status (its ``session_id`` and
        ``input_id``) to its terminal state.

        Returns a :class:`SendStatusResult` whose ``state`` is ``None`` when
        the session holds no such input. A session that is neither the
        identity's current session nor one it held before is refused
        (``data.kind`` ``session_not_held_by_identity``).
        """
        from .identity_first_models import SendStatusResult
        raw = await self._rpc(
            "meta/send_status",
            {"identity": identity, "session_id": session_id, "input_id": input_id},
        )
        if not isinstance(raw, dict):
            raise ValueError("meta/send_status returned a non-object result")
        return SendStatusResult.from_dict(raw)

    async def input_facts(self, identity: str, session_id: str, input_id: str) -> Any:
        """The facts of an input in a session ``identity`` has had
        (``meta/input_facts``): whether it is an urgent operator notice and
        whether the member was told of it, and whether the member
        acknowledged it. Name the input as for :meth:`send_status`: a keyed
        send's ``admitted`` status carries its ``session_id`` and
        ``input_id``.

        Returns an :class:`InputFactsResult` whose ``facts`` is ``None``
        when the session holds no such input. It is refused exactly as
        :meth:`send_status` is. A fact reads ``not_known`` when the runtime
        withheld it from the read.
        """
        from .identity_first_models import InputFactsResult
        raw = await self._rpc(
            "meta/input_facts",
            {"identity": identity, "session_id": session_id, "input_id": input_id},
        )
        if not isinstance(raw, dict):
            raise ValueError("meta/input_facts returned a non-object result")
        return InputFactsResult.from_dict(raw)

    async def dispatch(
        self,
        identity: str,
        dispatch_input: Any,
        *,
        track_turn: bool = False,
        expected_scope: Any = None,
    ) -> Any:
        """Dispatch content to any identity (addressable or internal).

        ``track_turn`` as for :meth:`send`.

        With ``expected_scope`` (a :class:`DeliveryScope` from :meth:`status`,
        persisted beforehand) the dispatch is scope-bound: exact content to the
        session the scope pins, never materialized, repaired, retargeted or
        prepared. It needs both ``idempotency_key`` and ``correlation_id``,
        does not combine with ``track_turn``, returns a
        :class:`ScopedDispatchResult` carrying the admission receipt, and
        raises :class:`StaleScopeError` when the scope moved. Recover a lost
        reply with :meth:`recover_delivery` and the same scope.
        """
        from .identity_first_models import DispatchResult, ScopedDispatchResult
        params: dict[str, Any] = {
            "identity": identity,
            "dispatch_input": dispatch_input.to_dict(),
        }
        if expected_scope is not None:
            if track_turn:
                raise ValueError("expected_scope does not combine with track_turn")
            params["expected_scope"] = expected_scope.to_dict()
            raw = await self._rpc("meta/dispatch", params)
            return ScopedDispatchResult.from_dict(raw) if isinstance(raw, dict) else raw
        if track_turn:
            params["track_turn"] = True
        raw = await self._rpc("meta/dispatch", params)
        return DispatchResult.from_dict(raw) if isinstance(raw, dict) else raw

    async def recover_delivery(
        self,
        identity: str,
        scope: Any,
        *,
        idempotency_key: str,
        correlation_id: str,
        timeout: float | None = None,
    ) -> Any:
        """Read one scoped delivery's state from the scope's ORIGINAL session.

        Never reads the identity's current session and never resubmits.
        ``ABSENT`` is an authoritative point-in-time miss and ``UNRESOLVED``
        an unreachable original owner; neither is permission to retry.
        ``timeout`` bounds the evidence read (seconds; gateway default when
        ``None``).
        """
        from .identity_first_models import ScopedRecovery
        params: dict[str, Any] = {
            "identity": identity,
            "scope": scope.to_dict(),
            "idempotency_key": idempotency_key,
            "correlation_id": correlation_id,
        }
        if timeout is not None:
            params["timeout_ms"] = max(0, int(timeout * 1000))
        raw = await self._rpc("meta/recover_delivery", params)
        return ScopedRecovery.from_dict(raw) if isinstance(raw, dict) else raw

    async def dispatch_text(
        self,
        identity: str,
        text: str,
        *,
        origin: str = "system",
        correlation_id: str | None = None,
        idempotency_key: str | None = None,
        track_turn: bool = False,
        expected_scope: Any = None,
    ) -> Any:
        """Dispatch plain text; supply correlation and idempotency keys together.

        ``track_turn`` and ``expected_scope`` as for :meth:`dispatch`.
        """
        from .identity_first_models import DispatchInput
        di = DispatchInput(
            content=text, origin=origin, correlation_id=correlation_id,
            idempotency_key=idempotency_key,
        )
        return await self.dispatch(
            identity, di, track_turn=track_turn, expected_scope=expected_scope,
        )

    async def turn_result(self, identity: str, ticket: str) -> Any:
        """Read one ticketed turn (``meta/turn_result``): its state and,
        once completed, its OWN output."""
        from .identity_first_models import TurnResult
        raw = await self._rpc(
            "meta/turn_result", {"identity": identity, "ticket": ticket}
        )
        return TurnResult.from_dict(raw) if isinstance(raw, dict) else raw

    async def list_identities(self) -> list[Any]:
        """Typed roster listing via ``meta/console/list_identities``.

        One call returns every roster member as a
        :class:`~meerkat_meta.identity_first_models.ConsoleIdentityRecord`:
        ``identity``, current ``session_id`` binding, ``labels``,
        addressability and health. This is the supported identity -> session
        map.

        ``labels`` are display data, as the Console shows them. Under
        ``labels["role"]`` it lists the member's role in its mob (the name
        of its profile), whatever label named ``role`` the member carries;
        an agent with no live member is listed with its profile there,
        unless its declared labels name a role. It is not the member's
        profile or instruction authority. A member's instructions come from
        the mob definition the runtime was started with (its profiles and
        skills) and the projected roster, not from labels.

        Served over the gateway's console HTTP surface, so it requires
        ``rust_http_base_url`` (available once the gateway is started).
        Call it OUTSIDE build/tool callbacks (once around boot/reconcile,
        cached) rather than per member build.
        """
        from .identity_first_models import ConsoleIdentityRecord

        raw = await self._console_rpc("meta/console/list_identities", {})
        records = raw.get("identities", []) if isinstance(raw, dict) else []
        return [
            ConsoleIdentityRecord.from_dict(record)
            for record in records
            if isinstance(record, dict)
        ]

    async def _console_rpc(self, method: str, params: dict[str, Any]) -> Any:
        """One JSON-RPC call over the gateway's console HTTP route."""
        base = self.rust_http_base_url
        if not base:
            raise NotConnectedError(
                f"{method} is served over the console HTTP surface and requires "
                "rust_http_base_url; start the gateway or call "
                "runtime.set_rust_http_base('http://127.0.0.1:8081')"
            )
        request_id = _next_request_id(method)
        payload = _rpc_request(request_id, method, params)
        req = urllib_request.Request(
            base.rstrip("/") + "/console/rpc",
            data=json.dumps(payload).encode("utf-8"),
            method="POST",
            headers={
                "content-type": "application/json",
                "accept": "application/json",
            },
        )

        def _post() -> str:
            with urllib_request.urlopen(req) as response:
                return response.read().decode("utf-8", errors="replace")

        try:
            response_text = await asyncio.to_thread(_post)
        except HTTPError as exc:
            detail = exc.read().decode("utf-8", errors="replace")
            raise TransportError(
                f"console RPC {method} failed (status={exc.code}): {detail}"
            ) from exc
        except URLError as exc:
            raise TransportError(f"console RPC {method} failed: {exc.reason}") from exc
        response = json.loads(response_text)
        if "error" in response:
            raise _rpc_error_from_payload(
                response["error"], request_id=request_id, method=method
            )
        return response.get("result")

    async def subscribe(self, identity: str) -> Any:
        """Subscribe to identity-scoped events."""
        raw = await self._rpc("meta/subscribe", {"identity": identity})
        return raw

    async def registered_spec(self, identity: str) -> RegisteredSpec:
        """Return the identity's REGISTERED roster row and its digest.

        The full row (including ``additional_instructions``) the identity
        runtime holds and delivers under: not the roster provider's desired
        row, and not proof that the member's actor adopted every field. The
        read is informational; pass its ``spec_digest`` to :meth:`send` as
        ``expected_spec_digest`` and the gateway re-checks it before delivery.
        """
        from .identity_first_models import RegisteredSpec
        raw = await self._rpc("meta/registered_spec", {"identity": identity})
        return RegisteredSpec.from_dict(raw)

    async def status(self, identity: str) -> Any:
        """Return IdentityStatus for the given identity."""
        from .identity_first_models import IdentityStatus
        raw = await self._rpc("meta/status_identity", {"identity": identity})
        return IdentityStatus.from_dict(raw)

    async def inspect_identity(self, identity: str) -> Any:
        """Return execution-level inspection (output_preview, peer connectivity)."""
        from .identity_first_models import IdentityInspection
        raw = await self._rpc("meta/inspect_identity", {"identity": identity})
        return IdentityInspection.from_dict(raw)

    async def completion_cursor(self, identity: str) -> CompletionCursor | None:
        """Read the identity's completion cursor without touching its session.

        ``meta/completion_cursor`` is a cursor-only read: the gateway
        answers from the identity's in-memory completion cursor and never
        reads the member session. :meth:`inspect_identity` does read it (an
        execution snapshot on the member's session task), which a tight
        completion poll must avoid because it can hold a staged run.

        Returns ``None`` for a live alias with no identity authority (nothing
        tracks its turns; do not read that as "no turns yet"). Against a
        gateway predating the method this falls back to
        :meth:`inspect_identity`.
        """
        try:
            raw = await self._rpc("meta/completion_cursor", {"identity": identity})
        except RpcError as err:
            if err.code != _JSONRPC_METHOD_NOT_FOUND:
                raise
            return (await self.inspect_identity(identity)).completion_cursor
        if not isinstance(raw, dict):
            return None
        return _completion_cursor_from(raw, "completion_cursor")

    async def _server_wait(
        self, method: str, params: dict[str, Any], timeout: float
    ) -> dict[str, Any] | None:
        """Run a server-side wait (``meta/wait_for_completion``,
        ``meta/wait_for_turn``) with ``timeout`` as the caller's deadline.

        The gateway answers when the awaited change happens (it waits on the
        runtime's typed change signal) or, typed, at the deadline. Returns
        ``None`` against a gateway predating the method.
        """
        remaining = max(0.0, timeout)
        try:
            raw = await self._rpc(
                method,
                {**params, "timeout_ms": int(remaining * 1000)},
                transport_timeout=remaining + _SERVER_WAIT_TRANSPORT_HEADROOM_SECONDS,
            )
        except RpcError as err:
            if err.code != _JSONRPC_METHOD_NOT_FOUND:
                raise
            return None
        return raw if isinstance(raw, dict) else {}

    async def respawn(self, identity: str) -> Any:
        """Non-destructive durable recovery for an identity."""
        return await self._rpc("meta/respawn", {"identity": identity})

    async def retire(self, identity: str) -> Any:
        """Retire an identity through the standard retirement pipeline."""
        return await self._rpc("meta/retire", {"identity": identity})

    async def reset(self, identity: str) -> Any:
        """Destructive reset: the identity continues on a fresh session.

        The reset is not refused while the member has work in flight, as
        ``retire`` is. It cancels the run in flight (terminal ``cancelled``,
        not requeued) and cancels every input still queued on the member
        before the runtime starts it (terminal ``cancelled``, completion
        ``runtime_terminated``; ``abandoned`` for one Core still finds
        pending only when it archives the retired runtime; one already
        started is cancelled as the run in flight is); nothing moves to the
        fresh session, and the answer names none of them. A tracked turn
        settles ``failed`` (``turn_result``), a keyed send's admitted pair
        reads ``cancelled`` or ``abandoned`` (``send_status``), and an
        unkeyed, untracked send has no per-input read: a
        ``wait_for_completion`` on its baseline ends ``incarnation_changed``.

        To reset only an idle member, call ``retire`` first: it raises
        ``IdentityHistoryUnavailableError`` (``kind``
        ``"identity_wake_retryable"``) while the member is being woken or has
        work in flight, a queued input included, and interrupts nothing. Once
        it succeeds, ``reset`` ends no work unless a delivery woke the member
        in between. Do not decide a reset from rows of Core's runtime store:
        they are not a supported surface.
        """
        return await self._rpc("meta/reset", {"identity": identity})

    async def activate_member_instruction(
        self,
        identity: str,
        activation: dict[str, Any],
        *,
        transport_timeout: float | None = None,
    ) -> dict[str, Any]:
        """Append one keyed instruction activation to a member's current session.

        Deprecated since 0.9.11: keep standing instructions with
        :meth:`set_instruction`. This method keeps working.

        Host-only. ``activation`` is Meerkat's ``InstructionActivationRequest``
        (``revision``, ``activation_id``, ``expectation``, optional
        ``supersedes``, ``body``). The activation is a new transcript row that
        the member's next turn sees; history is never rewritten. Returns
        ``{"identity", "receipt"}``, where ``receipt["disposition"]`` is
        ``"applied"`` or ``"duplicate"``.

        A refusal raises ``RpcError`` with ``data["class"]`` set to
        ``"admission"`` (plus ``data["instruction_activation_code"]``, for
        example ``"session_busy"`` or ``"live_channel_open"``), ``"session"``
        (plus ``data["session_error_code"]`` and, when the request itself was
        refused, ``data["instruction_activation_error_code"]`` such as
        ``"digest_mismatch"`` or ``"effective_activation_conflict"``),
        ``"runtime"`` or ``"owner_task"``. Nothing is retried: on a
        ``session_busy`` or ``live_channel_open`` refusal, retry at your own
        next boundary.

        A call made while the member is mid-turn BLOCKS until that turn
        finalizes, so it can wait for a whole turn. It then applies at the
        boundary, never inside the turn, or raises ``session_busy`` if more
        runtime work is already queued there. ``transport_timeout`` (seconds)
        sets how long this call waits for the reply; it defaults to the
        transport's request timeout, so raise it for members with long turns.
        If the wait times out, the activation may still apply at the boundary:
        re-send the identical activation, which answers ``applied``,
        ``duplicate`` or the typed refusal.
        """
        raw = await self._rpc(
            "meta/member_activate_instruction",
            {"identity": identity, "activation": activation},
            transport_timeout=transport_timeout,
        )
        return raw if isinstance(raw, dict) else {}

    async def member_instruction_activations(
        self,
        identity: str,
        *,
        namespace: str | None = None,
        key: str | None = None,
        offset: int | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Read the durable instruction activations of a member's current session.

        Host-only. Returns ``{"identity", "page"}`` with Meerkat's
        ``InstructionActivationReadPage``.
        """
        params: dict[str, Any] = {"identity": identity}
        for name, value in (
            ("namespace", namespace),
            ("key", key),
            ("offset", offset),
            ("limit", limit),
        ):
            if value is not None:
                params[name] = value
        raw = await self._rpc("meta/member_instruction_activations", params)
        return raw if isinstance(raw, dict) else {}

    async def set_instruction(
        self,
        namespace: str,
        key: str,
        revision: int,
        body: str,
        target: dict[str, Any],
        *,
        content_sha256: str | None = None,
    ) -> dict[str, Any]:
        """Write one operator instruction for the members ``target`` selects.

        Host-only. ``target`` is ``{"kind": "mob"}`` (every member of the
        gateway's mob), ``{"kind": "profile", "profile": ...}`` or
        ``{"kind": "member", "identity": ...}``. A member target is for that
        member alone: Meta's verb refuses a target that carries
        ``include_forks``, and a record for a member and its forks is
        written by a Rust host that embeds Meta, through the mob handle's
        ``set_operator_instruction`` (:meth:`instruction_status` shows it).
        The slot is ``namespace`` (one your host owns) and ``key``;
        ``revision`` is at least 1 and strictly increasing per slot;
        ``body`` is the exact text, at most 256 KiB. ``content_sha256``
        (``"sha256:<hex>"`` of the body), when given, must be the body's.

        Returns Meerkat's write receipt once the record is durable:
        ``disposition`` (``"committed"``, or ``"duplicate"`` for an exact
        repeat), ``generation`` and ``matched_members``. Each selected member
        receives the instruction at its next run start, never inside a run;
        :meth:`instruction_status` reports it. A refusal raises ``RpcError``
        with ``data["instruction_set_code"]``, for example
        ``"stale_revision"`` or ``"body_too_large"``.
        """
        params: dict[str, Any] = {
            "namespace": namespace,
            "key": key,
            "revision": revision,
            "body": body,
            "target": dict(target),
        }
        if content_sha256 is not None:
            params["content_sha256"] = content_sha256
        raw = await self._rpc("meta/set_instruction", params)
        return raw if isinstance(raw, dict) else {}

    async def revoke_instruction(
        self,
        namespace: str,
        key: str,
        revision: int,
    ) -> dict[str, Any]:
        """Revoke one operator instruction at a higher revision.

        Host-only. The record keeps its target; the members it selected drop
        the instruction at their next run start. Returns Meerkat's write
        receipt, as :meth:`set_instruction` does.
        """
        raw = await self._rpc(
            "meta/revoke_instruction",
            {"namespace": namespace, "key": key, "revision": revision},
        )
        return raw if isinstance(raw, dict) else {}

    async def instruction_status(
        self,
        *,
        namespace: str | None = None,
        key: str | None = None,
        identity: str | None = None,
        profile: str | None = None,
        offset: int | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Read the operator instructions of the gateway's mob and one page of members.

        Host-only; read from committed state, so no member is woken.
        ``namespace`` and ``key`` narrow the records; ``identity`` or
        ``profile`` narrows the members; ``offset`` and ``limit`` (1 to 200,
        100 by default) page them. Returns ``{"mob_id", "generation",
        "desired", "members"}`` (plus ``"next_offset"`` when there is another
        page): each record with its ``target``, and each member, named by its
        ``identity``, with its delivery and per-slot state. Advisory values
        such as a pending reason can be new to this SDK: keep an unknown one
        as it is.
        """
        params: dict[str, Any] = {}
        for name, value in (
            ("namespace", namespace),
            ("key", key),
            ("identity", identity),
            ("profile", profile),
            ("offset", offset),
            ("limit", limit),
        ):
            if value is not None:
                params[name] = value
        raw = await self._rpc("meta/instruction_status", params)
        return raw if isinstance(raw, dict) else {}

    async def prune_member_system_rows(
        self,
        identity: str,
        remove: list[dict[str, Any]],
        *,
        retire_superseded_activation_bodies: bool = False,
        expected_parent_revision: str | None = None,
        note: str | None = None,
    ) -> dict[str, Any]:
        """Remove named ordinary System rows from a member's current session.

        Host-only. ``remove`` names each row as a member history read showed
        it: ``{"index": <0-based message index>, "content_sha256":
        "sha256:<64 lowercase hex>"}``, the SHA-256 of the row's content as
        UTF-8 text (``"sha256:" + hashlib.sha256(content.encode()).hexdigest()``).
        Only ordinary System rows are removed; the rows after a removed one
        move up. With ``retire_superseded_activation_bodies`` the same
        commit also retires the body of every superseded instruction
        activation (a key's newest body is never retired).
        ``expected_parent_revision`` is an optional extra compare-and-swap;
        the per-row digest is the main guard. ``note`` is the audit note (the
        commit's reason kind is always ``system-row-prune``). The member is
        not woken and no model is called.

        Returns ``{"identity", "session_id", "pruned", "removed_rows",
        "retired_bodies", "message_count", "revision"}`` (plus
        ``"parent_revision"`` when ``pruned``); ``pruned`` is ``False`` when
        nothing was named and there was nothing to retire.

        Raises :class:`SystemRowPruneRefusedError` (``-32602``) for a refused
        row, with its ``index`` and ``cause``, and
        :class:`TranscriptRevisionConflictError` (``-32602``) for a stale
        ``expected_parent_revision``, with ``expected`` and ``actual``;
        nothing was written. Chaining calls on the returned ``revision``
        fails whenever a turn ran in between: the per-row digest is the guard
        to rely on, and a conflict means read the history again. A member
        running a turn raises ``RpcError`` ``-32015``: retry when it is idle.
        A session Core holds raises :class:`IdentityWakeHeldError` (its
        ``kind`` and ``durable_resume_hold`` name the hold). Any other
        failure is ``RpcError`` ``-32000``, its message naming the cause (no
        current session, a member placed on another host, an archived
        session, a malformed document).
        """
        params: dict[str, Any] = {"identity": identity, "remove": list(remove)}
        if retire_superseded_activation_bodies:
            params["retire_superseded_activation_bodies"] = True
        if expected_parent_revision is not None:
            params["expected_parent_revision"] = expected_parent_revision
        if note is not None:
            params["note"] = note
        raw = await self._rpc("meta/prune_member_system_rows", params)
        return raw if isinstance(raw, dict) else {}

    async def compact_member(
        self,
        identity: str,
        *,
        floor_tokens: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        """Compact a member's conversation now.

        Host-only (``meta/compact_member``); the Console's RPC route does
        not forward it. The member runs one maintenance turn that compacts
        its conversation: the older turns are summarized and the most recent
        ones are kept. The call costs one model turn and two in-place
        rebuilds of the member, one before that turn and one after it, on
        the same conversation. A ``meta/compact_member`` call that is
        admitted rebuilds the identity, whether it then compacts, compacts
        nothing or fails. On a 0.9.15 gateway a completed call keeps an
        identity's listing and management of the mobs it created with
        its own tools (one run; a call that times out, or completes
        without compacting, rebuilds by the same step: read from the
        source, not run), unless the same-session step does not serve
        its member (see the RPC reference); against a gateway on 0.9.9
        through 0.9.14 the call costs it that, and upgrading does not
        give it back (see the ``meta/compact_member`` section of the
        RPC reference). Where the cost applies, have the identity
        destroy a mob it created before the call if it must not be
        left running unmanaged. Call it against a 0.9.15 gateway: on 0.9.9
        through 0.9.14 a call that fails leaves the agent with the call's
        low compaction threshold. Against an earlier gateway a
        changed instruction that waits for a compaction takes effect with
        it: an update answered ``applies_after_compaction`` because the
        member's model takes a system instruction only ahead of the
        conversation. The gateway now applies such a change at the member's
        next run and needs no compaction for it.

        ``floor_tokens`` is the member's compaction threshold for that one
        turn, in tokens (gateway default 1024, a positive integer). A
        conversation shorter than the floor is left as it is, so name a
        lower floor for a shorter one; a conversation of only a few turns
        may not get smaller whatever the floor, and the call can then fail
        with ``compact_member_completion_failed`` (see the RPC reference).
        Always check the result's
        ``compaction_applied``: ``False`` means the conversation holds no
        fewer messages than before the call, so treat it as not compacted.

        ``timeout`` (seconds; gateway default 60) is how long the gateway
        watches the maintenance turn. It bounds the watching, not the turn:
        past it the call raises even if the compaction completes later. The
        gateway holds the call for longer than ``timeout`` (a further 5
        seconds of watching, and the two rebuilds), so this call waits for
        the reply for ``timeout`` plus 30 seconds, whatever the transport's
        own request timeout is. If that wait ends first, the transport's
        timeout error is raised and the gateway still owns the operation;
        a second call for the member then raises ``compact_member_busy``
        while it does.

        Returns the gateway's result as it is: ``{"identity", "session_id",
        "floor_tokens", "messages_before", "messages_after",
        "compaction_applied", "head_revision", "last_rewrite_reason"}``. The
        message counts, ``compaction_applied`` and the revision facts are
        ``None`` when the gateway has no transcript-edit service.

        A failure raises ``RpcError`` (``-32000``) whose ``data["kind"]``
        names it, with ``data["stage"]``, ``data["operation_id"]`` and
        ``data["identity"]``: ``compact_member_busy`` (a compaction already
        owns the member), ``compact_member_refused`` (the member has no
        durable session), ``compact_member_timeout`` (``stage``
        ``"terminal_pending"``: the turn has not ended, or its end is not
        known, and the gateway keeps the operation; ``"profile_restored"``:
        the turn completed after the deadline and the member is back on its
        own threshold), ``compact_member_completion_failed`` (the turn ended
        without success; ``data["completion_type"]`` says how),
        ``compact_member_superseded`` (the member was rebuilt or replaced
        meanwhile), ``compact_member_admission_pending``,
        ``compact_member_admission_failed``,
        ``compact_member_observation_failed`` and
        ``compact_member_rebuild_failed``. The list is open: a kind or a
        stage it does not name reaches the caller the same way, and a later
        release may change which stage a failure reports. A gateway whose
        wiring cannot serve the verb raises ``RpcError`` ``-32016`` before
        anything changes. Raises ``ValueError``, before any request, for a
        ``timeout`` that is not a finite number of at least one millisecond.
        """
        if timeout is not None and (
            isinstance(timeout, bool)
            or not isinstance(timeout, (int, float))
            or not math.isfinite(timeout)
            or timeout < 0.001
        ):
            raise ValueError(
                "timeout must be a finite number of at least 0.001 seconds or None"
            )
        params: dict[str, Any] = {"identity": identity}
        if floor_tokens is not None:
            params["floor_tokens"] = floor_tokens
        if timeout is not None:
            params["timeout_ms"] = int(timeout * 1000)
        watched_seconds = (
            _COMPACT_MEMBER_DEFAULT_TIMEOUT_SECONDS if timeout is None else timeout
        )
        raw = await self._rpc(
            "meta/compact_member",
            params,
            transport_timeout=(
                watched_seconds + _COMPACT_MEMBER_TRANSPORT_HEADROOM_SECONDS
            ),
        )
        return raw if isinstance(raw, dict) else {}

    async def grant_tool(
        self,
        identity: str,
        *,
        tool: str | None = None,
        family: str | None = None,
        duration_ms: int | None = None,
        expires_at_ms: int | None = None,
        reason: str | None = None,
        decision_ref: str | None = None,
    ) -> dict[str, Any]:
        """Grant one of an identity's grant-gated tool names or tool families.

        Name exactly one of ``tool`` and ``family``: the gate the member's
        next build resolves (its profile's ``tools.grant_gated`` joined with
        its role's) must name it. Bound the grant by exactly one of
        ``duration_ms`` and ``expires_at_ms`` (UNIX ms), at most the
        gateway's maximum lifetime. ``decision_ref`` records your own
        reference to the decision you made before issuing, as attribution.
        The grant applies across the member's respawns and the gateway's
        restarts, opens the tool at the member's next model request and wakes
        nothing. Returns ``{"grant": {...}, "applies": ...}``: ``applies``
        says whether the grant applies to the member's running build
        (``"now"``, ``"not_mounted"`` or ``"at_next_build"``). It is
        advisory, and an older gateway leaves it out.

        Raises :class:`ToolGrantRequestRefusedError` for a refused request.
        """
        if (tool is None) == (family is None):
            raise ValueError("name exactly one of tool and family")
        target: dict[str, Any] = (
            {"kind": "tool", "name": tool}
            if tool is not None
            else {"kind": "family", "family": family}
        )
        params: dict[str, Any] = {"identity": identity, "target": target}
        if duration_ms is not None:
            params["duration_ms"] = duration_ms
        if expires_at_ms is not None:
            params["expires_at_ms"] = expires_at_ms
        if reason is not None:
            params["reason"] = reason
        if decision_ref is not None:
            params["decision_ref"] = decision_ref
        raw = await self._rpc("meta/tool_grants/grant", params)
        return raw if isinstance(raw, dict) else {}

    async def revoke_tool_grant(
        self, grant_id: str, *, reason: str | None = None
    ) -> dict[str, Any]:
        """Revoke one of this gateway's identity grants.

        Idempotent: revoking a grant that already ended answers it as it
        stands. Returns ``{"grant": {...}, "changed": bool}``. Raises
        :class:`ToolGrantRequestRefusedError` (``not_found``) for a grant
        this gateway's mob does not hold.
        """
        params: dict[str, Any] = {"grant_id": grant_id}
        if reason is not None:
            params["reason"] = reason
        raw = await self._rpc("meta/tool_grants/revoke", params)
        return raw if isinstance(raw, dict) else {}

    async def list_tool_grants(
        self, identity: str, *, include_ended: bool = False
    ) -> dict[str, Any]:
        """List an identity's scoped tool grants, each due one read as expired.

        Ended (expired or revoked) grants are listed only with
        ``include_ended``. Returns ``{"grants": [...]}``, with an
        ``"unreadable"`` list naming any stored grant the gateway cannot read.
        For an identity on the mob's roster the result also carries
        ``"gate"``: ``"running"``, what the member's live build gates and the
        names it ignored as not mounted (``None`` while no build of it is
        live on the gateway), and ``"next_build"``, the gate its next build
        resolves. The gate is advisory, and an older gateway leaves it out.
        """
        raw = await self._rpc(
            "meta/tool_grants/list",
            {"identity": identity, "include_ended": include_ended},
        )
        return raw if isinstance(raw, dict) else {}

    async def tool_grant_audit(
        self,
        identity: str,
        *,
        after_sequence: int | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Read one page of an identity's grant audit log.

        Returns ``{"rows": [...]}``, with ``"next_sequence"`` while more rows
        may follow: pass it as ``after_sequence`` to read the next page.
        """
        params: dict[str, Any] = {"identity": identity}
        if after_sequence is not None:
            params["after_sequence"] = after_sequence
        if limit is not None:
            params["limit"] = limit
        raw = await self._rpc("meta/tool_grants/audit", params)
        return raw if isinstance(raw, dict) else {}

    async def realm_mcp_servers(self) -> dict[str, Any]:
        """List the installation realm's own MCP servers, for review.

        Returns ``{"servers": [...], "generation": int}``: the definitions
        the realm's own config document lists (never the ones it inherits),
        which name their secret slots and hold no value, and the document's
        generation, which :meth:`realm_mcp_install` checks. Served by the
        stdio gateway only.
        """
        raw = await self._rpc("meta/realm_mcp/servers", {})
        return raw if isinstance(raw, dict) else {}

    async def realm_mcp_install(
        self, server: dict[str, Any], *, expected_generation: int
    ) -> dict[str, Any]:
        """Add a reviewed server definition to the realm's own document.

        Written only while the document is still at ``expected_generation``
        (the generation :meth:`realm_mcp_servers` read) and lists no server
        of that name; returns ``{"generation": int}``, the next one. Raises
        :class:`RealmMcpRefusedError` (``generation_conflict``,
        ``server_exists``, ``invalid_server``, ``no_document``) with nothing
        written, and :class:`RealmMcpOutcomeUnknownError` when the write
        began and its result is not known.
        """
        raw = await self._rpc(
            "meta/realm_mcp/install",
            {"server": server, "expected_generation": expected_generation},
        )
        return raw if isinstance(raw, dict) else {}

    async def realm_mcp_set_secret(
        self, server: dict[str, Any], env: str, value: str
    ) -> dict[str, Any]:
        """Store the value of secret slot ``env`` of a reviewed definition.

        ``server`` is the definition as :meth:`realm_mcp_servers` listed it:
        the value binds to exactly that definition, and is refused
        (``definition_changed``) once the document no longer lists it.
        Setting again replaces the value. The value is sent once, in this
        request, and appears in no answer, error or log line. Returns ``{}``.
        Raises :class:`RealmMcpUnavailableError` on a launch whose credential
        store did not open.
        """
        raw = await self._rpc(
            "meta/realm_mcp/set_secret",
            {"server": server, "env": env, "value": value},
        )
        return raw if isinstance(raw, dict) else {}

    async def realm_mcp_remove_secret(
        self, server: dict[str, Any], env: str, *, removal: str = "current"
    ) -> dict[str, Any]:
        """Remove the value of secret slot ``env`` of a reviewed definition.

        ``removal`` is ``"current"`` (the document still lists exactly the
        definition) or ``"obsolete"`` (cleanup after the definition was
        replaced or removed: refused ``still_current`` while the document
        lists a definition that launches as this one did). Returns ``{}``.
        """
        if removal not in ("current", "obsolete"):
            raise ValueError('removal is "current" or "obsolete"')
        raw = await self._rpc(
            "meta/realm_mcp/remove_secret",
            {"server": server, "env": env, "removal": removal},
        )
        return raw if isinstance(raw, dict) else {}

    async def reconcile(self) -> Any:
        """Re-run restore_flow with fresh roster from the provider.

        Picks up roster changes (added/removed/modified identities) and
        topology changes without restarting the runtime.
        """
        return await self._rpc("meta/reconcile_identity", {})

    async def identity_bootstrap_status(self) -> IdentityBootstrapStatus:
        """Return typed materialization status for the bootstrap roster."""
        raw = await self._rpc("meta/status_identity_bootstrap", {})
        return IdentityBootstrapStatus.from_dict(raw)

    async def wait_identity_bootstrap(
        self,
        *,
        timeout: float | None = None,
        target: str = "materialized",
    ) -> IdentityBootstrapStatus:
        """Wait for identity bootstrap materialization or startup readiness.

        ``target="materialized"`` waits for every roster identity to finish
        warming. ``target="startup_ready"`` additionally waits for the active
        members' startup-ready signals.
        """
        if target not in {"materialized", "startup_ready"}:
            raise ValueError("target must be 'materialized' or 'startup_ready'")
        if timeout is not None and (
            isinstance(timeout, bool)
            or not isinstance(timeout, (int, float))
            or not math.isfinite(timeout)
            or timeout < 0
        ):
            raise ValueError("timeout must be a non-negative finite number or None")
        params: dict[str, Any] = {"target": target}
        if self._rpc_admission_closed():
            raise NotConnectedError("runtime not started — no transport available")
        server_wait_seconds = (
            self._transport.request_timeout if timeout is None else timeout
        )
        # Always make the server-side deadline explicit. Otherwise ``None``
        # inherits the gateway handler's shorter generic RPC timeout while the
        # SDK waits against its transport default, silently truncating the
        # readiness barrier.
        params["timeout_ms"] = int(server_wait_seconds * 1000)
        raw = await self._rpc(
            "meta/wait_identity_bootstrap",
            params,
            transport_timeout=(
                server_wait_seconds
                + _IDENTITY_BOOTSTRAP_WAIT_TRANSPORT_HEADROOM_SECONDS
            ),
        )
        return IdentityBootstrapStatus.from_dict(raw)

    async def delete_identity(self, identity: str) -> Any:
        """Start the identity over: its earlier session is no longer resumed,
        and its next session starts empty.

        A live identity moves to a fresh session at once, without a wake. A
        retired identity stays retired and starts on a fresh session at its
        next wake. An identity with no history is left as it is, and an
        unlisted or retired identity is never made live. The agent keeps its
        name and its record: this never removes an agent. An identity a host
        intent declaration manages is refused with
        :class:`~meerkat_meta.errors.IdentityHostAdoptedError` (-32053). An
        identity created at run time, or adopted into the mob's identity
        store, starts over as a configured one does.
        """
        return await self._rpc("meta/delete_identity", {"identity": identity})

    async def wait_until_ready(
        self,
        identities: list[str],
        *,
        timeout: float = 60,
        poll_interval: float = 1.5,
    ) -> None:
        """Wait until all identities have completed their autonomous kickoff turn.

        Readiness is "at least one turn has completed" on the identity's
        completion cursor. The wait is event-driven: one server-side
        ``meta/wait_for_completion`` per identity (no baseline), which the
        gateway answers when the first completion is recorded. It never reads
        the member session and does not poll. An identity that has not
        materialized yet is simply waited for. ``timeout`` is the overall
        deadline.

        Only as compatibility, a gateway predating the server-side wait, or a
        live alias with no completion cursor, falls back to the old polling
        proxy (``poll_interval``): the cursor where one exists, else a
        non-None ``output_preview``, which under-reports an agent whose
        kickoff turn committed no assistant text.

        Raises ``TimeoutError`` naming the identities that did not become
        ready; an RPC error for an identity (an invalid identity) is raised as
        is.
        """
        import time
        deadline = time.monotonic() + timeout

        async def ready(identity: str) -> str | None:
            """``None`` once ready, else why not."""
            while True:
                remaining = deadline - time.monotonic()
                raw = await self._server_wait(
                    "meta/wait_for_completion", {"identity": identity}, remaining,
                )
                if raw is None or raw.get("outcome") == "untracked":
                    ready_now = await self._poll_ready_compat(
                        identity, deadline, poll_interval,
                    )
                    return None if ready_now else "timed_out"
                outcome = raw.get("outcome")
                if outcome == "completed":
                    return None
                # A failed kickoff run is not readiness; a server deadline
                # shorter than ours (clamped) is re-issued. Both keep waiting
                # while the caller's deadline allows.
                if outcome in ("run_failed", "timed_out") and deadline - time.monotonic() > 0:
                    continue
                return str(outcome)

        results = await asyncio.gather(
            *(ready(identity) for identity in identities), return_exceptions=True
        )
        for result in results:
            if isinstance(result, BaseException):
                raise result
        remaining = sorted(
            f"{identity} ({reason})" if reason != "timed_out" else identity
            for identity, reason in zip(identities, results)
            if reason is not None
        )
        if remaining:
            raise TimeoutError(
                f"identities did not become ready within {timeout}s: {remaining}"
            )

    async def _poll_ready_compat(
        self, identity: str, deadline: float, poll_interval: float
    ) -> bool:
        """Compatibility readiness poll for a gateway predating
        ``meta/wait_for_completion``, or a live alias with no cursor."""
        import time
        while True:
            try:
                inspection = await self.inspect_identity(identity)
                cursor = inspection.completion_cursor
                if (
                    cursor.turns > 0
                    if cursor is not None
                    else inspection.output_preview is not None
                ):
                    return True
            except Exception:
                pass
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return False
            await asyncio.sleep(min(poll_interval, remaining))

    async def shutdown(self) -> None:
        """Stop the runtime and its gateway. Idempotent.

        RPC admission closes at once. When the gateway's bounded cleanup does
        not settle, the error is raised and the runtime keeps the transport: a
        later ``shutdown()`` or ``connect()`` stops the same child again.
        """
        async with self._lifecycle_lock:
            self._running = False
            shutdown_task = self._shutdown_task
            if shutdown_task is None:
                transport = self._transport
                # Close RPC admission before the potentially long process
                # drain. Every concurrent shutdown below observes and awaits
                # the same task; connect waits for it before replacing the
                # gateway. The transport stays this runtime's until its stop
                # succeeds: a later shutdown() rejoins a failed stop on the
                # same transport and child.
                if transport is not None:
                    shutdown_task = self._schedule_transport_stop(transport)
        if shutdown_task is not None:
            # A cancelled caller must not cancel the runtime-owned cleanup.
            await asyncio.shield(shutdown_task)

    @property
    def is_running(self) -> bool:
        """Whether the runtime is connected and its gateway child, when it
        owns one, can still take requests.

        A runtime without a gateway (session-builder only) runs on its
        connected state alone. After the gateway child ended, ``connect()``
        alone does not replace it: call ``shutdown()``, then ``connect()``,
        which bootstraps a new child with the configured providers and init.
        """
        if not self._running:
            return False
        lifetime = getattr(self, "_gateway_lifetime", None)
        return lifetime is None or lifetime.error is None

    @property
    def gateway_ended(self) -> GatewayChildEndedError | None:
        """The bootstrapped gateway child's end, or ``None``.

        ``None`` while that child can take requests and for a runtime that
        never started one. Kept after ``shutdown()``; ``exit_code`` is
        ``None`` unless the process exit was observed.
        """
        lifetime = getattr(self, "_gateway_lifetime", None)
        return None if lifetime is None else lifetime.error

    @property
    def last_gateway_termination(self) -> TransportTermination | None:
        """What the last stop of this runtime's gateway transport observed.

        See ``PersistentTransport.last_termination``. Kept after
        ``shutdown()``; ``None`` while that gateway runs, before any stop, or
        without a gateway. An exit 0 without escalation is the process
        outcome only.
        """
        transport = self._transport
        if transport is None:
            transport = getattr(self, "_last_gateway_transport", None)
        return getattr(transport, "last_termination", None)

    @property
    def gateway_shutdown_horizon_ms(self) -> int | None:
        """The shutdown horizon this runtime's gateway advertised, as accepted.

        Milliseconds (see ``PersistentTransport.advertised_shutdown_horizon_ms``).
        A process that supervises this application waits at least this long,
        plus the transport's own TERM and KILL graces, before it kills the
        gateway. ``None`` without a running gateway or when the gateway
        advertised no valid horizon.
        """
        return getattr(self._transport, "advertised_shutdown_horizon_ms", None)

    @property
    def host_tool_call_time_limit_ms(self) -> int | None:
        """How long this runtime's gateway waits for the answer to one host
        tool call, as it advertised it.

        Milliseconds: 120000 with the stock gateway. A tool handler that
        outlasts it is cut: the agent is given a tool timeout and the
        handler's task is cancelled (see :class:`HostToolCall`). One call
        can have less, for one under a shorter ``tools.tool_timeouts`` entry;
        :attr:`HostToolCall.time_limit_ms` is what that call has. ``None``
        without a running gateway or when the gateway advertised none.
        """
        return getattr(self._transport, "advertised_host_tool_call_time_limit_ms", None)

    async def wait_gateway_ended(
        self, timeout: float | None = None
    ) -> GatewayChildEndedError | None:
        """Wait until the bootstrapped gateway child ends and return its record.

        Returns at once with ``None`` for a runtime without a gateway child,
        and ``None`` on timeout. Cancelling the wait affects nothing else.
        """
        lifetime = getattr(self, "_gateway_lifetime", None)
        if lifetime is None:
            return None
        loop = asyncio.get_running_loop()
        deadline = None if timeout is None else loop.time() + timeout
        while True:
            ended = lifetime.error
            if ended is not None:
                return ended
            if deadline is not None and loop.time() >= deadline:
                return None
            await asyncio.sleep(0.05)


class _RuntimeGatewayCleanup:
    """A runtime's gateway cleanup, for a caller that has no runtime."""

    def __init__(self, runtime: MetaRuntime):
        self._runtime = runtime

    async def shutdown(self) -> None:
        """Retry the retained gateway's stop: the runtime's ``shutdown()``."""
        await self._runtime.shutdown()

    @property
    def last_termination(self) -> TransportTermination | None:
        """The runtime's ``last_gateway_termination``."""
        return self._runtime.last_gateway_termination


def _stop_failure(task: asyncio.Task[Any]) -> BaseException | None:
    """The stop task's own failure, exactly as raised; ``None`` while it
    runs, once it was cancelled, or when it succeeded."""
    if not task.done() or task.cancelled():
        return None
    return task.exception()


def _stop_succeeded(task: asyncio.Task[Any]) -> bool:
    return task.done() and not task.cancelled() and task.exception() is None


def _attach_gateway_cleanup(error: BaseException, cleanup: _RuntimeGatewayCleanup) -> None:
    """Hand the runtime's cleanup to the exception that propagates, keeping
    its identity, type and chain.

    An exception that refuses the attribute (its ``__setattr__`` raises)
    propagates unchanged without it; the refusal is logged, and the runtime
    still keeps the gateway transport.
    """
    try:
        error.gateway_cleanup = cleanup  # type: ignore[attr-defined]
    except BaseException:
        # Whatever the refusal raised, it must never replace the exception
        # that is propagating.
        _log.warning(
            "could not attach gateway_cleanup to a propagating %s; the runtime "
            "keeps the gateway transport, unreachable from this exception",
            type(error).__name__,
            exc_info=True,
        )


def _log_unobserved_stop_failure(task: asyncio.Task[Any]) -> None:
    # The caller that waited for this stop was cancelled: its failure would
    # otherwise reach nobody. The runtime keeps the transport either way.
    failure = _stop_failure(task)
    if failure is not None:
        _log.error(
            "gateway stop failed after its caller was cancelled; the runtime "
            "keeps the transport",
            exc_info=failure,
        )


def _fresh_host_transport(transport: Any) -> PersistentTransport:
    """Check a host gateway transport before anything is handed to it."""
    if not isinstance(transport, PersistentTransport):
        raise TypeError(
            "a host gateway transport must be a PersistentTransport, such as an "
            f"AdoptedGatewayTransport; got {type(transport).__name__}"
        )
    if not transport._is_fresh():
        raise GatewayTransportConflictError(
            "a host gateway transport serves one connect, and this one was already "
            "started or stopped; give gateway_transport() a factory to connect again"
        )
    return transport


class IdentityAgentHandle:
    """Identity-scoped agent handle for delivery, lifecycle, and observation."""

    def __init__(self, runtime: MetaRuntime, identity: str):
        self._runtime = runtime
        self._identity = identity

    @property
    def identity(self) -> str:
        return self._identity

    async def send(
        self,
        content: Any,
        *,
        track_turn: bool = False,
        expected_spec_digest: str | None = None,
        idempotency_key: str | None = None,
        handling_mode: str | None = None,
        notice: str | None = None,
    ) -> Any:
        """Send conversational content (Addressable only; ``idempotency_key``,
        ``handling_mode`` and ``notice`` as for :meth:`MetaRuntime.send`)."""
        if notice is None:
            return await self._runtime.send(
                self._identity,
                content,
                track_turn=track_turn,
                expected_spec_digest=expected_spec_digest,
                idempotency_key=idempotency_key,
                handling_mode=handling_mode,
            )
        return await self._runtime.send(
            self._identity,
            content,
            track_turn=track_turn,
            expected_spec_digest=expected_spec_digest,
            idempotency_key=idempotency_key,
            handling_mode=handling_mode,
            notice=notice,
        )

    async def send_status(self, session_id: str, input_id: str) -> Any:
        """An input's state in a session this identity has had (see
        :meth:`MetaRuntime.send_status`)."""
        return await self._runtime.send_status(self._identity, session_id, input_id)

    async def input_facts(self, session_id: str, input_id: str) -> Any:
        """The facts of an input in a session this identity has had (see
        :meth:`MetaRuntime.input_facts`)."""
        return await self._runtime.input_facts(self._identity, session_id, input_id)

    async def registered_spec(self) -> RegisteredSpec:
        """This identity's registered row (see :meth:`MetaRuntime.registered_spec`)."""
        return await self._runtime.registered_spec(self._identity)

    async def dispatch(
        self,
        dispatch_input: Any,
        *,
        track_turn: bool = False,
        expected_scope: Any = None,
    ) -> Any:
        """Dispatch with a DispatchInput object (``expected_scope`` as for
        :meth:`MetaRuntime.dispatch`)."""
        return await self._runtime.dispatch(
            self._identity,
            dispatch_input,
            track_turn=track_turn,
            expected_scope=expected_scope,
        )

    async def dispatch_text(
        self,
        text: str,
        *,
        origin: str = "system",
        correlation_id: str | None = None,
        idempotency_key: str | None = None,
        track_turn: bool = False,
        expected_scope: Any = None,
    ) -> Any:
        """Dispatch plain text without constructing DispatchInput."""
        return await self._runtime.dispatch_text(
            self._identity,
            text,
            origin=origin,
            correlation_id=correlation_id,
            idempotency_key=idempotency_key,
            track_turn=track_turn,
            expected_scope=expected_scope,
        )

    async def recover_delivery(
        self,
        scope: Any,
        *,
        idempotency_key: str,
        correlation_id: str,
        timeout: float | None = None,
    ) -> Any:
        """Recover one scoped delivery of this identity (see
        :meth:`MetaRuntime.recover_delivery`)."""
        return await self._runtime.recover_delivery(
            self._identity,
            scope,
            idempotency_key=idempotency_key,
            correlation_id=correlation_id,
            timeout=timeout,
        )

    async def turn_result(self, ticket: str) -> Any:
        """Read the ticketed turn ``ticket`` of this identity."""
        return await self._runtime.turn_result(self._identity, ticket)

    async def wait_for_turn(
        self,
        ticket: str,
        *,
        timeout: float = 90,
        poll_interval: float = 0.5,
    ) -> Any:
        """Wait for the turn ``ticket`` names and return ITS typed result.

        ``ticket`` is the ``turn_ticket`` of a send/dispatch made with
        ``track_turn=True``. Unlike :meth:`wait_for_completion`, no other
        delivery to this identity (a peer message, a scheduled turn, a fork
        completion wake) can satisfy this wait, and the output is the turn's
        own, from its committed run result.

        Returns the completed :class:`~meerkat_meta.TurnResult`. Read
        :attr:`~meerkat_meta.TurnResult.output_status` before the text: only
        ``TEXT`` carries ``output`` (``output_truncated`` says whether it was
        cut); ``EMPTY`` means the turn committed no text; ``NO_OWN_RESULT``
        means the runtime folded the input into a run already in progress or
        deduplicated it onto an earlier admission; ``UNAVAILABLE`` means the
        gateway cannot report per-turn output.

        Raises :class:`~meerkat_meta.errors.TurnFailedError` when the turn
        failed, :class:`~meerkat_meta.errors.TurnUnknownError` when the
        gateway knows no such turn for this identity, and ``TimeoutError``.

        Event-driven: one server-side ``meta/wait_for_turn``, which the
        gateway answers when the ticket settles. ``timeout`` is the deadline.
        ``poll_interval`` applies only against a gateway predating that
        method, which is polled with ``meta/turn_result`` instead.
        """
        import time
        from .errors import WaitEndedError
        from .identity_first_models import TurnResult
        deadline = time.monotonic() + timeout
        while True:
            raw = await self._runtime._server_wait(
                "meta/wait_for_turn",
                {"identity": self._identity, "ticket": ticket},
                deadline - time.monotonic(),
            )
            if raw is None:
                return await self._poll_turn_compat(
                    ticket, timeout=timeout, poll_interval=poll_interval
                )
            wait = raw.get("wait")
            if wait == "shutting_down" and raw.get("state") == "pending":
                raise WaitEndedError(self._identity, "shutting_down", f"turn {ticket}")
            # A server deadline shorter than ours (clamped) is re-issued.
            if (
                wait == "timed_out"
                and raw.get("state") == "pending"
                and deadline - time.monotonic() > 0
            ):
                continue
            return self._settled_turn(TurnResult.from_dict(raw), ticket, timeout)

    def _settled_turn(self, result: Any, ticket: str, timeout: float) -> Any:
        from .errors import TurnFailedError, TurnUnknownError
        from .identity_first_models import TurnState
        if result.state is TurnState.COMPLETED:
            return result
        if result.state is TurnState.FAILED:
            raise TurnFailedError(self._identity, ticket, result.error or "")
        if result.state is TurnState.UNKNOWN:
            raise TurnUnknownError(self._identity, ticket)
        raise TimeoutError(
            f"turn {ticket} of identity {self._identity!r} did not "
            f"complete within {timeout}s"
        )

    async def _poll_turn_compat(
        self, ticket: str, *, timeout: float, poll_interval: float
    ) -> Any:
        """Compatibility wait for a gateway predating ``meta/wait_for_turn``."""
        import time
        from .identity_first_models import TurnState
        deadline = time.monotonic() + timeout
        while True:
            result = await self.turn_result(ticket)
            remaining = deadline - time.monotonic()
            if result.state is not TurnState.PENDING or remaining <= 0:
                return self._settled_turn(result, ticket, timeout)
            await asyncio.sleep(min(poll_interval, remaining))

    async def status(self) -> Any:
        """Return IdentityStatus."""
        return await self._runtime.status(self._identity)

    async def inspect(self) -> Any:
        """Return execution-level inspection (output_preview, peers)."""
        return await self._runtime.inspect_identity(self._identity)

    async def completion_cursor(self) -> CompletionCursor | None:
        """Read this identity's completion cursor without touching its session
        (see :meth:`MetaRuntime.completion_cursor`)."""
        return await self._runtime.completion_cursor(self._identity)

    async def wait_until_ready(self, *, timeout: float = 60) -> None:
        """Wait until this identity's autonomous kickoff turn has completed."""
        await self._runtime.wait_until_ready(
            [self._identity], timeout=timeout,
        )

    async def wait_for_completion(
        self,
        baseline: CompletionCursor,
        *,
        timeout: float = 90,
        poll_interval: float = 0.5,
    ) -> str | None:
        """Wait until a turn completes past ``baseline``.

        ``baseline`` is the ``completion_baseline`` returned by :meth:`send`,
        :meth:`dispatch`, or :meth:`dispatch_text`. This compares cursors, so
        two consecutive turns emitting byte-identical text are still two
        distinct completions.

        IDENTITY-WIDE: any completion on this identity after ``baseline``
        satisfies the wait (a peer message, a scheduled turn, a fork
        completion wake), and the returned preview is the session's latest
        output, not necessarily your turn's. To wait for one specific turn,
        use :meth:`wait_for_turn` with a ticket (``track_turn=True``), as
        :meth:`send_and_wait` does.

        Do not mix ticket waits and cursor waits on one identity: a ticket can
        settle before the identity health monitor counts the same turn on the cursor,
        so a later ``wait_for_output(after=baseline)`` or ``wait_for_completion``
        can be satisfied by that earlier turn. Cursor waits stay identity-wide.

        Event-driven: one server-side ``meta/wait_for_completion``, which
        the gateway answers when a completion is recorded (it never reads the
        member session and does not poll); the output is then read once.
        ``timeout`` is the deadline. ``poll_interval`` applies only against a
        gateway predating that method, which is polled instead.

        Returns the ``output_preview`` read at completion (``None`` if the
        turn committed no assistant text).

        Raises ``TimeoutError`` if no turn completes in time, and
        ``RuntimeError`` if the identity's runtime incarnation changed — turn
        counts do not carry across incarnations, so that is reported rather
        than guessed at in either direction.
        """
        await self._await_cursor_past(baseline, timeout, poll_interval)
        return (await self.inspect()).output_preview

    async def _await_cursor_past(
        self, baseline: CompletionCursor, timeout: float, poll_interval: float
    ) -> CompletionCursor:
        """Wait server-side until this identity's cursor moves past
        ``baseline`` and return it; raise as :meth:`wait_for_completion`."""
        import time
        from .errors import WaitEndedError
        deadline = time.monotonic() + timeout
        while True:
            raw = await self._runtime._server_wait(
                "meta/wait_for_completion",
                {"identity": self._identity, "after": baseline.to_dict()},
                deadline - time.monotonic(),
            )
            if raw is None:
                return await self._poll_cursor_past_compat(baseline, timeout, poll_interval)
            cursor = _completion_cursor_from(raw, "completion_cursor")
            outcome = raw.get("outcome")
            if outcome == "completed" and cursor is not None:
                return cursor
            if cursor is None or outcome == "untracked":
                raise CompletionCursorUnavailableError(
                    self._identity, "this is a live alias with no identity authority"
                )
            if outcome == "incarnation_changed":
                raise RuntimeError(
                    f"completion baseline {baseline} for identity "
                    f"{self._identity!r} belongs to a superseded runtime "
                    f"incarnation (now {cursor}); capture a fresh baseline"
                )
            if outcome == "timed_out":
                # A server deadline shorter than ours (clamped) is re-issued.
                if deadline - time.monotonic() > 0:
                    continue
                raise TimeoutError(
                    f"identity {self._identity!r} did not complete a turn past "
                    f"{baseline} within {timeout}s"
                )
            raise WaitEndedError(self._identity, str(outcome), f"baseline {baseline}")

    async def _poll_cursor_past_compat(
        self, baseline: CompletionCursor, timeout: float, poll_interval: float
    ) -> CompletionCursor:
        """Compatibility wait for a gateway predating
        ``meta/wait_for_completion``."""
        import time
        deadline = time.monotonic() + timeout
        while True:
            cursor = await self.completion_cursor()
            if cursor is None:
                raise CompletionCursorUnavailableError(
                    self._identity,
                    "the gateway predates the completion contract or this is a "
                    "live alias with no identity authority",
                )
            progress = cursor.progress_since(baseline)
            if progress is CompletionProgress.COMPLETED:
                return cursor
            if progress is CompletionProgress.INCARNATION_CHANGED:
                raise RuntimeError(
                    f"completion baseline {baseline} for identity "
                    f"{self._identity!r} belongs to a superseded runtime "
                    f"incarnation (now {cursor}); capture a fresh baseline"
                )
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(
                    f"identity {self._identity!r} did not complete a turn past "
                    f"{baseline} within {timeout}s"
                )
            await asyncio.sleep(min(poll_interval, remaining))

    async def send_and_wait(
        self,
        content: Any,
        *,
        timeout: float = 90,
        poll_interval: float = 0.5,
        require_attribution: bool = False,
    ) -> str | None:
        """Send, then wait for the turn that send started and return its output.

        Returns the text of :meth:`send_and_wait_outcome`; use that method for
        the typed :class:`~meerkat_meta.AwaitedTurn`, which says whether the
        text is attributed to this send. The contract:

        - Tracked (a ``turn_driven`` member): the send carries a turn ticket
          and the wait is per-admission, so another delivery to this identity
          cannot satisfy it and the text is this turn's own committed output
          (``None`` when it committed none). Text cut at the gateway's bound
          emits :class:`~meerkat_meta.errors.TurnOutputTruncatedWarning`; a
          turn that completed without output of its own returns ``None`` with
          :class:`~meerkat_meta.errors.TurnOutputUnavailableWarning`.
        - Untracked (an ``autonomous_host`` member, the default mode; an
          externally bound member; host human input; a bridge that cannot
          report output; ``runtime_refused``; ``session_rotated``; a gateway
          predating turn tickets): the call waits on the identity-wide
          completion cursor, as before, and emits
          :class:`~meerkat_meta.errors.TurnTrackingUnavailableWarning`
          naming the ``turn_unavailable`` code. That text is NOT attributed:
          another delivery's turn may have produced it
          (``AwaitedTurn.attributed`` is ``False`` and
          ``AwaitedTurn.untracked_code`` carries the code).
        - ``require_attribution=True`` raises
          :class:`~meerkat_meta.errors.TurnTrackingUnavailableError` in
          every untracked case instead of waiting identity-wide.
        - ``not_delivered`` (nothing ran) raises
          :class:`~meerkat_meta.errors.TurnNotDeliveredError`.

        The send happens exactly once; nothing here ever resends. Every
        failure after admission carries the send result as ``admission``:
        a transport or RPC failure of the exact-ticket wait is retried, for
        that ticket only, until ``timeout`` and then raises
        :class:`~meerkat_meta.errors.PostAdmissionObservationError` (with
        ``ticket``); ``TurnFailedError`` / ``TurnUnknownError`` /
        ``WaitEndedError`` carry it; a turn still pending at ``timeout``
        raises :class:`~meerkat_meta.errors.TurnWaitTimeoutError` (a
        ``TimeoutError``).
        """
        return (await self._send_outcome(
            content, timeout=timeout, poll_interval=poll_interval,
            require_attribution=require_attribution,
        )).text

    async def send_and_wait_outcome(
        self,
        content: Any,
        *,
        timeout: float = 90,
        poll_interval: float = 0.5,
        require_attribution: bool = False,
    ) -> Any:
        """:meth:`send_and_wait`, returning the typed
        :class:`~meerkat_meta.AwaitedTurn` (``text``, ``attributed``,
        ``admission``, ``ticket``, ``output_status``, ``untracked_code``)."""
        return await self._send_outcome(
            content, timeout=timeout, poll_interval=poll_interval,
            require_attribution=require_attribution,
        )

    async def dispatch_and_wait(
        self,
        dispatch_input: Any,
        *,
        timeout: float = 90,
        poll_interval: float = 0.5,
        require_attribution: bool = False,
    ) -> str | None:
        """Dispatch, then wait for the turn it started and return its output
        (the contract of :meth:`send_and_wait`; the typed form is
        :meth:`dispatch_and_wait_outcome`)."""
        return (await self._dispatch_outcome(
            dispatch_input, timeout=timeout, poll_interval=poll_interval,
            require_attribution=require_attribution,
        )).text

    async def dispatch_and_wait_outcome(
        self,
        dispatch_input: Any,
        *,
        timeout: float = 90,
        poll_interval: float = 0.5,
        require_attribution: bool = False,
    ) -> Any:
        """:meth:`dispatch_and_wait`, returning the typed
        :class:`~meerkat_meta.AwaitedTurn`."""
        return await self._dispatch_outcome(
            dispatch_input, timeout=timeout, poll_interval=poll_interval,
            require_attribution=require_attribution,
        )

    async def dispatch_text_and_wait(
        self,
        text: str,
        *,
        origin: str = "system",
        correlation_id: str | None = None,
        idempotency_key: str | None = None,
        timeout: float = 90,
        poll_interval: float = 0.5,
        require_attribution: bool = False,
    ) -> str | None:
        """:meth:`dispatch_text` plus the wait, in one call (the contract of
        :meth:`send_and_wait`; the typed form is
        :meth:`dispatch_text_and_wait_outcome`)."""
        return (await self._dispatch_text_outcome(
            text, origin=origin, correlation_id=correlation_id,
            idempotency_key=idempotency_key, timeout=timeout,
            poll_interval=poll_interval,
            require_attribution=require_attribution,
        )).text

    async def dispatch_text_and_wait_outcome(
        self,
        text: str,
        *,
        origin: str = "system",
        correlation_id: str | None = None,
        idempotency_key: str | None = None,
        timeout: float = 90,
        poll_interval: float = 0.5,
        require_attribution: bool = False,
    ) -> Any:
        """:meth:`dispatch_text_and_wait`, returning the typed
        :class:`~meerkat_meta.AwaitedTurn`."""
        return await self._dispatch_text_outcome(
            text, origin=origin, correlation_id=correlation_id,
            idempotency_key=idempotency_key, timeout=timeout,
            poll_interval=poll_interval,
            require_attribution=require_attribution,
        )

    # Each public method reaches the warning through exactly one of these
    # helpers, so the warnings point at the caller's line.

    async def _send_outcome(self, content: Any, **wait: Any) -> Any:
        result = await self.send(content, track_turn=True)
        return await self._await_admitted(result, "send", **wait)

    async def _dispatch_outcome(self, dispatch_input: Any, **wait: Any) -> Any:
        result = await self.dispatch(dispatch_input, track_turn=True)
        return await self._await_admitted(result, "dispatch", **wait)

    async def _dispatch_text_outcome(
        self,
        text: str,
        *,
        origin: str,
        correlation_id: str | None,
        idempotency_key: str | None,
        **wait: Any,
    ) -> Any:
        result = await self.dispatch_text(
            text, origin=origin, correlation_id=correlation_id,
            idempotency_key=idempotency_key, track_turn=True,
        )
        return await self._await_admitted(result, "dispatch", **wait)

    async def _await_admitted(
        self,
        result: Any,
        operation: str,
        *,
        timeout: float,
        poll_interval: float,
        require_attribution: bool,
    ) -> Any:
        """Wait for an admitted delivery and say whether the result is its own.

        Everything raised here happens after admission, so every exception
        (including a warning a caller escalated with
        ``filterwarnings("error")``) keeps its type and carries the admission
        and ticket."""
        try:
            return await self._await_admitted_inner(
                result, operation, timeout=timeout, poll_interval=poll_interval,
                require_attribution=require_attribution,
            )
        except BaseException as failure:
            _attach_admission(failure, result, getattr(result, "turn_ticket", None))
            raise

    async def _await_admitted_inner(
        self,
        result: Any,
        operation: str,
        *,
        timeout: float,
        poll_interval: float,
        require_attribution: bool,
    ) -> Any:
        """Warnings raised here are attributed five frames up: this method,
        :meth:`_await_admitted`, the ``_*_outcome`` helper, the public method,
        then the caller."""
        from .identity_first_models import AwaitedTurn
        ticket = getattr(result, "turn_ticket", None)
        if ticket is not None:
            turn = await self._observe_admitted_turn(
                result, ticket, operation, timeout=timeout, poll_interval=poll_interval,
            )
            return AwaitedTurn(
                text=self._text_of_turn(turn, operation, stacklevel=6),
                attributed=True,
                admission=result,
                ticket=ticket,
                output_status=turn.output_status,
            )
        from .errors import (
            TurnNotDeliveredError,
            TurnTrackingUnavailableError,
            TurnTrackingUnavailableWarning,
        )
        unavailable = getattr(result, "turn_unavailable", None)
        if unavailable is not None and not unavailable.delivered:
            refused = TurnNotDeliveredError(
                self._identity, operation, unavailable.code, unavailable.reason,
            )
            refused.admission = result
            raise refused
        code = unavailable.code if unavailable is not None else None
        reason = unavailable.reason if unavailable is not None else None
        if require_attribution:
            raise TurnTrackingUnavailableError(
                self._identity, operation, result, code, reason,
            )
        detail = (
            f"{code}: {reason}"
            if code is not None
            else "the gateway returned no turn ticket (it predates turn tickets)"
        )
        warnings.warn(
            f"{operation} for identity {self._identity!r} could not track its "
            f"own turn ({detail}); waiting on the identity-wide completion "
            "cursor instead, which another delivery's completion can also "
            "satisfy, so the result is not attributed to this delivery",
            TurnTrackingUnavailableWarning,
            stacklevel=5,
        )
        from .errors import PostAdmissionObservationError, TurnWaitTimeoutError
        try:
            text = await self._wait_for_admission(
                result, operation, timeout=timeout, poll_interval=poll_interval,
            )
        # RPC and transport failures are observation failures. The cursor
        # path's own errors (a wait that ended, no baseline, a superseded
        # incarnation, a live alias, the persistent transport's plain
        # RuntimeError on a response timeout or closed stdout) and caller
        # cancellation keep their type and semantics; each still carries the
        # admission, with no ticket, so the caller never redispatches.
        except (RpcError, TransportError, NotConnectedError) as err:
            raise PostAdmissionObservationError(
                self._identity, operation, result, None, attempts=1,
            ) from err
        except TimeoutError as expired:
            raise TurnWaitTimeoutError(
                self._identity, None, timeout, result,
            ) from expired
        except BaseException as failure:
            _attach_admission(failure, result, None)
            raise
        return AwaitedTurn(
            text=text, attributed=False, admission=result, untracked_code=code,
        )

    async def _observe_admitted_turn(
        self,
        result: Any,
        ticket: str,
        operation: str,
        *,
        timeout: float,
        poll_interval: float,
    ) -> Any:
        """Wait for an admitted delivery's own turn, by its ticket only.

        A transport or RPC failure of the wait retries the same exact-ticket
        observation, with bounded backoff, until the caller's deadline; the
        delivery is never repeated. The turn's typed outcomes (failed,
        unknown, wait ended, still pending at the deadline) are raised with
        the admission result attached."""
        deadline = time.monotonic() + timeout
        try:
            return await self._observe_admitted_turn_loop(
                result, ticket, operation, deadline, timeout, poll_interval,
            )
        # Caller cancellation (during the wait or a retry backoff) and any
        # unexpected failure keep their type and propagate unchanged, with
        # the admission and ticket attached. Typed outcomes already carry it.
        except BaseException as failure:
            _attach_admission(failure, result, ticket)
            raise

    async def _observe_admitted_turn_loop(
        self,
        result: Any,
        ticket: str,
        operation: str,
        deadline: float,
        timeout: float,
        poll_interval: float,
    ) -> Any:
        from .errors import (
            PostAdmissionObservationError,
            TurnFailedError,
            TurnUnknownError,
            TurnWaitTimeoutError,
            WaitEndedError,
        )
        attempts = 0
        while True:
            attempts += 1
            try:
                return await self.wait_for_turn(
                    ticket,
                    timeout=max(0.0, deadline - time.monotonic()),
                    poll_interval=poll_interval,
                )
            except (TurnFailedError, TurnUnknownError, WaitEndedError) as outcome:
                outcome.admission = result
                raise
            except TimeoutError as expired:
                raise TurnWaitTimeoutError(
                    self._identity, ticket, timeout, result,
                ) from expired
            except _OBSERVATION_FAILURES as failure:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise PostAdmissionObservationError(
                        self._identity, operation, result, ticket, attempts=attempts,
                    ) from failure
                _log.debug(
                    "%s for identity %r: observing admitted turn %s failed "
                    "(attempt %d), retrying the exact-ticket wait: %s",
                    operation, self._identity, ticket, attempts, failure,
                )
                backoff = min(
                    _OBSERVATION_RETRY_INITIAL_SECONDS * (2 ** min(attempts - 1, 5)),
                    _OBSERVATION_RETRY_MAX_SECONDS,
                    remaining,
                )
                await asyncio.sleep(backoff)

    def _text_of_turn(
        self, turn: Any, operation: str, *, stacklevel: int = 4,
    ) -> str | None:
        """The ``*_and_wait`` return value for a completed turn: its text, or
        ``None`` when it committed none. Truncated text and "no output of its
        own" are never returned silently: each emits a typed warning."""
        from .errors import TurnOutputTruncatedWarning, TurnOutputUnavailableWarning
        from .identity_first_models import TurnOutputStatus
        if turn.output_status is TurnOutputStatus.TEXT:
            if turn.output_truncated:
                warnings.warn(
                    f"{operation} for identity {self._identity!r}: turn "
                    f"{turn.ticket} returned text cut at the gateway's bound",
                    TurnOutputTruncatedWarning,
                    stacklevel=stacklevel,
                )
            return turn.output
        if turn.output_status is TurnOutputStatus.EMPTY:
            return None
        warnings.warn(
            f"{operation} for identity {self._identity!r}: turn {turn.ticket} "
            f"completed without output of its own "
            f"({turn.output_status.value if turn.output_status else 'unknown'}); "
            "returning None",
            TurnOutputUnavailableWarning,
            stacklevel=stacklevel,
        )
        return None

    async def _wait_for_admission(
        self,
        result: Any,
        operation: str,
        *,
        timeout: float,
        poll_interval: float,
    ) -> str | None:
        baseline = getattr(result, "completion_baseline", None)
        if baseline is None:
            raise RuntimeError(
                f"{operation} returned no completion_baseline for identity "
                f"{self._identity!r}; the gateway predates the completion "
                "contract, so the turn cannot be awaited without an unsound "
                "text comparison"
            )
        return await self.wait_for_completion(
            baseline, timeout=timeout, poll_interval=poll_interval,
        )

    async def wait_for_output(
        self,
        *,
        timeout: float = 90,
        poll_interval: float = 1.5,
        after: CompletionCursor | None = None,
        baseline: str | None = None,
        turn: str | None = None,
    ) -> str:
        """Wait until this identity produces an output_preview.

        No client-side polling: the member is read, then the call waits
        server-side (``meta/wait_for_completion``) for the next completion
        past the cursor that read saw, and reads again. Output only changes
        when a turn commits, so nothing is missed between reads.
        ``poll_interval`` applies only to gateways that predate the
        server-side wait.

        Pass ``turn`` (the ``turn_ticket`` of a send/dispatch made with
        ``track_turn=True``) to wait for that exact turn and return ITS
        output; this is the per-admission path. It raises
        :class:`~meerkat_meta.errors.TurnOutputUnavailableError` (with the
        typed ``status``) when that turn completed without text of its own,
        and warns :class:`~meerkat_meta.errors.TurnOutputTruncatedWarning`
        when the text was cut.

        Pass ``after`` (a :class:`CompletionCursor` from a send/dispatch
        result) to wait past a baseline, equivalent to
        :meth:`wait_for_completion` except that it also requires non-empty
        output. That is IDENTITY-WIDE: another delivery's completion also
        satisfies it, and the output is the session's latest.
        Do not mix ticket waits and cursor waits on one identity: a ticket can
        settle before the identity health monitor counts the same turn on the cursor,
        so a later ``wait_for_output(after=baseline)`` or ``wait_for_completion``
        can be satisfied by that earlier turn. Cursor waits stay identity-wide.

        ``baseline`` (a str) is DEPRECATED and UNSOUND: it waits until
        ``output_preview`` differs from the text you passed, so two
        consecutive turns that legitimately produce identical output are
        indistinguishable from no turn at all, and the call sleeps out its
        entire timeout. Use ``after``, :meth:`wait_for_completion`, or
        :meth:`send_and_wait` instead.

        With neither argument this returns as soon as the identity has ANY
        committed output — including output from an earlier turn.

        Raises TimeoutError if timeout expires.
        """
        import time
        if turn is not None:
            if after is not None or baseline is not None:
                raise ValueError("pass 'turn' alone, not with 'after' or 'baseline'")
            from .errors import TurnOutputUnavailableError
            from .identity_first_models import TurnOutputStatus
            result = await self.wait_for_turn(
                turn, timeout=timeout, poll_interval=poll_interval,
            )
            if result.output_status is not TurnOutputStatus.TEXT or not result.output:
                raise TurnOutputUnavailableError(
                    self._identity,
                    turn,
                    result.output_status.value if result.output_status else "unknown",
                )
            return self._text_of_turn(result, "wait_for_output") or result.output
        if baseline is not None:
            if after is not None:
                raise ValueError("pass either 'after' or the deprecated 'baseline', not both")
            warnings.warn(
                "wait_for_output(baseline=<text>) is unsound: consecutive turns "
                "may produce identical output, in which case it never fires and "
                "sleeps out the full timeout. Use wait_for_output(after=<cursor>) "
                "or send_and_wait()/dispatch_and_wait().",
                DeprecationWarning,
                stacklevel=2,
            )
        deadline = time.monotonic() + timeout
        if baseline is not None:
            def accept(preview: str) -> bool:
                return preview != baseline
        else:
            def accept(preview: str) -> bool:
                return True
        output = await self._wait_for_output_where(
            accept, deadline=deadline, poll_interval=poll_interval, after=after
        )
        if output is None:
            raise TimeoutError(
                f"identity {self._identity!r} did not produce output within {timeout}s"
            )
        return output

    async def wait_for_output_containing(
        self,
        needle: str,
        *,
        timeout: float = 90,
        poll_interval: float = 1.5,
    ) -> str:
        """Wait until output_preview contains the given substring.

        Event-driven, as :meth:`wait_for_output`: each completion is waited
        for server-side and the member is read once per completion.
        ``poll_interval`` applies only to gateways that predate the
        server-side wait.
        """
        import time
        deadline = time.monotonic() + timeout
        output = await self._wait_for_output_where(
            lambda preview: needle in preview,
            deadline=deadline,
            poll_interval=poll_interval,
        )
        if output is None:
            raise TimeoutError(
                f"identity {self._identity!r} did not produce output "
                f"containing {needle!r} within {timeout}s"
            )
        return output

    async def _wait_for_output_where(
        self,
        accept: Callable[[str], bool],
        *,
        deadline: float,
        poll_interval: float,
        after: CompletionCursor | None = None,
    ) -> str | None:
        """Read the member's output whenever it can have changed: now
        (unless ``after`` is given), then once per completion, each waited
        for server-side. Returns the first accepted output, or ``None`` at
        ``deadline``."""
        import time
        cursor = after
        if cursor is None:
            inspection = await self.inspect()
            if inspection.output_preview and accept(inspection.output_preview):
                return inspection.output_preview
            cursor = inspection.completion_cursor
            if cursor is None:
                raise CompletionCursorUnavailableError(
                    self._identity,
                    "this is a live alias with no identity authority, so there "
                    "is no completion to wait for",
                )
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return None
            try:
                cursor = await self._await_cursor_past(cursor, remaining, poll_interval)
            except TimeoutError:
                return None
            inspection = await self.inspect()
            if inspection.output_preview and accept(inspection.output_preview):
                return inspection.output_preview
            observed = inspection.completion_cursor
            if (
                observed is not None
                and observed.progress_since(cursor) is CompletionProgress.COMPLETED
            ):
                # The read already reflects a later turn; wait past that one.
                cursor = observed

    async def subscribe(self) -> Any:
        return await self._runtime.subscribe(self._identity)

    async def respawn(self) -> Any:
        return await self._runtime.respawn(self._identity)

    async def retire(self) -> Any:
        return await self._runtime.retire(self._identity)

    async def reset(self) -> Any:
        return await self._runtime.reset(self._identity)

    async def delete_identity(self) -> Any:
        return await self._runtime.delete_identity(self._identity)


def _require_active_live_handle(
    handle: ActiveLiveChannelHandle | object,
) -> ActiveLiveChannelHandle:
    if not isinstance(handle, ActiveLiveChannelHandle):
        raise TypeError("operation requires an active live channel handle")
    handle.to_dict()
    return handle


def _announcement_member(member: AnnouncementMember | dict[str, str]) -> dict[str, str]:
    """A member param as the gateway takes it: ``{"mob_id", "identity"}``."""
    if isinstance(member, AnnouncementMember):
        return member.to_dict()
    return dict(member)


_WITHOUT_MOB_ADDRESSING = (
    "this gateway does not honour mob_id: it would ignore it and answer for its own mob"
)


class _MobView(MetaRuntime):
    """A runtime as one mob of its host sees it: every request names the mob.

    The view of ``runtime`` for the mob ``mob_id`` sends through the
    runtime's own paths and adds ``mob_id`` on each of them: the JSON-RPC
    requests, the console RPC, the multipart upload and the event streams.
    Before the first of them it has the runtime read the gateway's
    ``mob_addressing`` capability (once per started transport) and refuses,
    typed, without it. A request that names a mob already (a method's own
    ``mob_id``) is sent as the caller wrote it.

    It holds no state: everything it reads is the runtime's, live, and it
    refuses every write. It is how a :class:`MobHandle` for a named mob
    reaches the wire; it is never handed out.
    """

    def __init__(self, runtime: MetaRuntime, mob_id: str):
        object.__setattr__(self, "_viewed", runtime)
        object.__setattr__(self, "_mob_id", mob_id)

    def __getattr__(self, name: str) -> Any:
        # Only reached for what the view does not define: the runtime's state.
        return getattr(object.__getattribute__(self, "_viewed"), name)

    def __setattr__(self, name: str, value: Any) -> None:
        raise AttributeError(f"a mob view holds no state (tried to set {name!r})")

    def files(self, *, bearer_token: str, timeout: float = 180.0) -> FileClient:
        raise CapabilityUnavailableError("file transfers require the launch mob")

    async def _addressed(self, method: str, params: dict[str, Any] | None) -> dict[str, Any]:
        """``params`` naming this view's mob, unless they name one already."""
        await self._viewed._require_feature(
            MOB_ADDRESSING, method=method, without=_WITHOUT_MOB_ADDRESSING
        )
        addressed = dict(params) if params is not None else {}
        if addressed.get("mob_id") is None:
            addressed["mob_id"] = self._mob_id
        return addressed

    async def _rpc(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        *,
        transport_timeout: float | None = None,
        origin_call: _instruction_origin.Call | None = None,
    ) -> Any:
        return await self._viewed._rpc(
            method,
            await self._addressed(method, params),
            transport_timeout=transport_timeout,
            origin_call=origin_call,
        )

    def _rpc_sync(self, method: str, params: dict[str, Any] | None = None) -> Any:
        raise NotImplementedError("a request that names a mob is sent with the async call")

    async def _console_rpc(self, method: str, params: dict[str, Any]) -> Any:
        return await self._viewed._console_rpc(method, await self._addressed(method, params))

    def sse_bridge(self) -> SseBridge:
        return SseBridge(self._viewed, mob_id=self._mob_id)


class MobHandle:
    """Proxy for the Meerkat MobHandle API via JSON-RPC.

    Returns typed result objects instead of raw dicts.

    ``runtime.mob_handle()`` is the handle of the mob the launch names;
    ``runtime.mob(mob_id)`` is the same handle for another mob of the host,
    and every call it makes carries that ``mob_id``. A method with a
    ``mob_id`` of its own (the announcement methods, an event query) sends
    the caller's value when one is given, and the handle's otherwise.
    """

    def __init__(self, runtime: MetaRuntime):
        self._runtime = runtime

    @property
    def mob_id(self) -> str | None:
        """The id of the mob this handle names; ``None`` for the handle of
        the mob the launch names, whose requests name no mob."""
        return self._runtime._mob_id if isinstance(self._runtime, _MobView) else None

    async def status(self) -> StatusResult:
        """Return the current runtime status."""
        raw = await self._runtime._rpc("meta/status")
        return StatusResult.from_dict(raw)

    async def capabilities(self) -> CapabilitiesResult:
        """Return the runtime's advertised capabilities."""
        raw = await self._runtime._rpc("meta/capabilities")
        return CapabilitiesResult.from_dict(raw)

    async def spawn(self, spec: DiscoverySpec) -> SpawnResult:
        """Spawn a mob member from a full discovery spec."""
        raw = await self._runtime._rpc("meta/spawn_member", spec.to_dict())
        return SpawnResult.from_dict(raw)

    async def spawn_member(self, module_id: str) -> SpawnResult:
        """Spawn a mob member by module ID."""
        raw = await self._runtime._rpc("meta/spawn_member", {"module_id": module_id})
        return SpawnResult.from_dict(raw)

    async def spawn_profile_member(
        self,
        profile: str,
        meerkat_id: str,
        *,
        initial_message: str | None = None,
        kickoff_notices: KickoffNotices | None = None,
    ) -> ProfileMemberSpawnResult:
        """Spawn a member from one of the mob's profiles.

        This is the member form of ``meta/spawn_member``: ``profile`` names a
        profile of the mob's definition, ``meerkat_id`` names the member, and
        ``initial_message`` is the member's first message, when it has one.
        The member is not a roster agent: nothing is declared, and the member
        is gone once it is retired.

        ``kickoff_notices`` says whether the phases of the member's kickoff
        are told to its wired peers. ``"wired_peers"`` is what a spawn that
        states nothing does. ``"off"`` tells them nothing and changes nothing
        else: the first message is recorded and run once as before, and the
        member's own status holds the kickoff's phase. The option is per
        spawn and is recorded with the member. A value outside the two raises
        ``ValueError`` before anything is sent. A gateway of 0.9.22 or
        earlier does not read the option: the notices are sent there.

        Args:
            profile: Profile name from the mob's definition.
            meerkat_id: Identity of the member to spawn.
            initial_message: Optional first message for the member.
            kickoff_notices: ``"wired_peers"``, ``"off"``, or ``None`` to
                state nothing.
        """
        params: dict[str, Any] = {"profile": profile, "meerkat_id": meerkat_id}
        if initial_message is not None:
            params["initial_message"] = initial_message
        if kickoff_notices is not None:
            if kickoff_notices not in KICKOFF_NOTICES:
                raise ValueError(
                    "kickoff_notices: expected 'wired_peers' or 'off', "
                    f"got {kickoff_notices!r}"
                )
            params["kickoff_notices"] = kickoff_notices
        raw = await self._runtime._rpc("meta/spawn_member", params)
        return ProfileMemberSpawnResult.from_dict(raw)

    async def reconcile(self, modules: list[str]) -> ReconcileResult:
        """Reconcile the mob to match the given module list."""
        raw = await self._runtime._rpc("meta/reconcile", {"modules": modules})
        return ReconcileResult.from_dict(raw)

    async def subscribe_events(
        self,
        scope: str = "mob",
        last_event_id: str | None = None,
        agent_id: str | None = None,
    ) -> SubscribeResult:
        """Subscribe to runtime events with an optional scope filter."""
        params: dict[str, Any] = {"scope": scope}
        if last_event_id is not None:
            params["last_event_id"] = last_event_id
        if agent_id is not None:
            params["agent_id"] = agent_id
        raw = await self._runtime._rpc("meta/events/subscribe", params)
        return SubscribeResult.from_dict(raw)

    async def resolve_routing(self, recipient: str, **kwargs: Any) -> RoutingResolution:
        """Resolve a routing target for the given recipient."""
        raw = await self._runtime._rpc(
            "meta/routing/resolve", {"recipient": recipient, **kwargs}
        )
        return RoutingResolution.from_dict(raw)

    async def send_delivery(self, **kwargs: Any) -> DeliveryResult:
        """Send a delivery payload through the routing layer."""
        raw = await self._runtime._rpc("meta/delivery/send", kwargs)
        return DeliveryResult.from_dict(raw)

    async def memory_query(
        self,
        query: str | dict[str, Any] | None = None,
        **kwargs: Any,
    ) -> MemoryQueryResult:
        """Query the assertion ledger by entity/topic/store filters.

        Passing a string sends it as ``query``; the stock runtime applies it
        as a case-insensitive substring filter across entity, topic, and fact
        (reason for conflict signals), after the exact ``entity``/``topic``/
        ``store`` filters.
        """
        if isinstance(query, dict):
            params = {**query, **kwargs}
        elif query is None:
            params = {**kwargs}
        elif isinstance(query, str):
            params = {"query": query, **kwargs}
        else:
            raise TypeError("memory_query query must be a string, dict, or None")
        raw = await self._runtime._rpc("meta/memory/query", params)
        return MemoryQueryResult.from_dict(raw)

    async def remember_agent_memory(
        self,
        identity: str,
        *,
        title: str,
        body: str,
        tags: list[str] | None = None,
        realm: str | None = None,
        review_by_ms: int | None = None,
    ) -> AgentMemoryRecord:
        """Persist a durable memory record for an identity-scoped agent.

        ``review_by_ms`` gives the record a review-by time, in milliseconds
        since the Unix epoch: the time after which the record is due for a
        second look. A record past its time is still recalled and listed,
        after the records that are not past theirs. The record is written
        first and its time second: the result's ``review_by_ms`` is the time
        the record holds then, and where the time could not be stored the
        record is written all the same and ``review_by_not_stored`` says why
        (``review_by_not_stored_kind`` is the reason as a token).
        """
        params: dict[str, Any] = {
            "identity": identity,
            "title": title,
            "body": body,
        }
        if realm is not None:
            params["realm"] = realm
        if tags is not None:
            params["tags"] = list(tags)
        if review_by_ms is not None:
            params["review_by_ms"] = review_by_ms
        raw = await self._runtime._rpc("meta/agent_memory/remember", params)
        return AgentMemoryRecord.from_dict(raw)

    async def recall_agent_memory(
        self,
        identity: str,
        *,
        realm: str | None = None,
        selection: str | None = None,
        query_text: str | None = None,
        query_terms: list[str] | None = None,
        max_entries: int | None = None,
        record_id: str | None = None,
    ) -> list[AgentMemoryRecord]:
        """Recall durable memory records for an identity-scoped agent.

        With ``record_id``, read the one record that id names (its active
        version, or nothing when it has none); the selection, the query and
        ``max_entries`` are then not consulted. A record that holds a
        review-by time carries it as ``review_by_ms``, and the records past
        their time come after the others.
        """
        params: dict[str, Any] = {"identity": identity}
        if record_id is not None:
            params["record_id"] = record_id
        if realm is not None:
            params["realm"] = realm
        if selection is not None:
            params["selection"] = selection
        if query_text is not None:
            params["query_text"] = query_text
        if query_terms is not None:
            params["query_terms"] = list(query_terms)
        if max_entries is not None:
            params["max_entries"] = max_entries
        raw = await self._runtime._rpc("meta/agent_memory/recall", params)
        return list(AgentMemoryRecallResult.from_dict(raw).records)

    async def forget_agent_memory(
        self,
        identity: str,
        memory_id: str | None,
        *,
        realm: str | None = None,
        record_id: str | None = None,
    ) -> AgentMemoryForgetResult:
        """Withdraw a record from future recall. SQLite retains its text until purge.

        ``memory_id`` names one version: a version an update replaced is
        withdrawn alone and the record stays recalled. ``record_id`` names
        the record: its active version is withdrawn. If both IDs are given,
        they must belong to the same record. Pass ``None`` as ``memory_id``
        to name the record by ``record_id`` alone.

        With bundled SQLite, keep the ``memory_id`` from the successful
        reply for purge: it names the revision actually withdrawn. A retry
        that says ``deleted=False`` does not recover a lost receipt. With a
        custom provider that does not return the retired revision from its
        write, confirm that revision before purging.
        """
        if memory_id is None and record_id is None:
            raise ValueError("forget_agent_memory needs a memory_id or a record_id")
        params: dict[str, Any] = {"identity": identity}
        if memory_id is not None:
            params["memory_id"] = memory_id
        if record_id is not None:
            params["record_id"] = record_id
        if realm is not None:
            params["realm"] = realm
        raw = await self._runtime._rpc("meta/agent_memory/forget", params)
        return AgentMemoryForgetResult.from_dict(raw)

    async def forget_agent_memory_in_scope(
        self,
        scope_kind: str,
        memory_id: str,
        *,
        scope_key: str | None = None,
        realm: str | None = None,
    ) -> AgentMemoryForgetResult:
        """Retire a memory record of a shared scope.

        ``scope_kind`` is ``"mob"`` (``scope_key`` is the mob id) or
        ``"realm"`` (no key). The record is tombstoned: no longer recalled,
        injected or listed to agents; its text stays in the store until it
        is purged. ``deleted`` is false for an unknown id, a record of
        another scope, or a record already tombstoned. An identity's own
        records are retired with :meth:`forget_agent_memory`.
        """
        scope: dict[str, Any] = {"kind": scope_kind}
        if scope_key is not None:
            scope["key"] = scope_key
        params: dict[str, Any] = {"scope": scope, "memory_id": memory_id}
        if realm is not None:
            params["realm"] = realm
        raw = await self._runtime._rpc("meta/agent_memory/forget_in_scope", params)
        return AgentMemoryForgetResult.from_dict(raw)

    async def purge_agent_memory(
        self,
        scope_kind: str,
        memory_id: str,
        *,
        scope_key: str | None = None,
        realm: str | None = None,
    ) -> AgentMemoryPurgeResult:
        """Blank the content of a tombstoned memory record, for good.

        ``scope_kind`` is ``"identity"`` (``scope_key`` is the identity),
        ``"mob"`` (the mob id) or ``"realm"`` (no key). The record must be
        tombstoned first (forget it); a record in any other state is
        refused. Its title, description, body and tags are blanked, and so
        are the earlier versions it replaced; the rows stay, tombstoned.
        Copies made from the record (a promotion, a derived record), any
        proposal made from it and session transcripts are not touched.
        """
        params: dict[str, Any] = {"memory_id": memory_id}
        if scope_kind == "identity":
            # An identity's record is named as forget names it.
            params["identity"] = scope_key
        else:
            scope: dict[str, Any] = {"kind": scope_kind}
            if scope_key is not None:
                scope["key"] = scope_key
            params["scope"] = scope
        if realm is not None:
            params["realm"] = realm
        raw = await self._runtime._rpc("meta/agent_memory/purge", params)
        return AgentMemoryPurgeResult.from_dict(raw)

    async def list_agent_memory_verdicts(
        self,
        identity: str,
        *,
        realm: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> AgentMemoryVerdictsPage:
        """List an identity's records under an open usage-audit verdict.

        The memory steward's usage audit queues a ``dead_weight`` verdict on
        a record that was put into turns while no reply depended on it. A
        page holds at most ``limit`` records (1 to 32, 16 by default), the
        one that has waited longest first; pass a page's ``next_cursor``
        back as ``cursor`` to read on. Each record is whole, with its usage
        figures and its open verdicts.

        A verdict's ``rationale`` is model-written text over transcripts
        that can include untrusted content: treat it as untrusted where it
        is shown to an agent.
        """
        params: dict[str, Any] = {"identity": identity}
        if realm is not None:
            params["realm"] = realm
        if cursor is not None:
            params["cursor"] = cursor
        if limit is not None:
            params["limit"] = limit
        raw = await self._runtime._rpc("meta/agent_memory/verdicts", params)
        return AgentMemoryVerdictsPage.from_dict(raw)

    async def keep_agent_memory(
        self,
        identity: str,
        record_id: str,
        *,
        reason: str,
        resolver: str | None = None,
        realm: str | None = None,
    ) -> AgentMemoryKeepResult:
        """Answer that an identity's record is kept, and say why.

        Every open ``dead_weight`` verdict on the record's current version
        is settled with ``reason`` (at most 400 bytes). ``record_id`` names
        the record; any of its versions' ids names it. ``resolver`` says
        who is recorded as having answered: ``"application"`` (the default)
        or ``"member"``, the agent ``identity`` names. ``kept`` is false
        when the id names no record of the identity with a current version.
        A keep recorded as the member's is not applied while what that
        identity writes is held for review: ``kept`` is false, nothing is
        settled and ``not_applied`` says why. The application's keep is
        always applied.
        An update or a forget of the record settles its verdicts too.
        """
        params: dict[str, Any] = {
            "identity": identity,
            "record_id": record_id,
            "reason": reason,
        }
        if resolver is not None:
            params["resolver"] = resolver
        if realm is not None:
            params["realm"] = realm
        raw = await self._runtime._rpc("meta/agent_memory/keep", params)
        return AgentMemoryKeepResult.from_dict(raw)

    async def update_agent_memory(
        self,
        identity: str,
        memory_id: str | None,
        *,
        title: str,
        body: str,
        tags: list[str] | None = None,
        realm: str | None = None,
        record_id: str | None = None,
        review_by_ms: int | None = None,
        clear_review_by: bool = False,
    ) -> AgentMemoryUpdateResult:
        """Supersede a durable memory record within its lineage.

        The new title/body/tags become the active record; the prior record
        stays retrievable with provenance and is no longer recalled. With
        the bundled store the new record keeps what the call cannot name: the
        kind and the description of the one it replaces, the tag that records
        how an agent learned the fact, and, while the body is unchanged, the
        evidence and the verification claim that back it.

        ``memory_id`` names the active version to replace. ``record_id``
        names the record: its active version is edited, whichever version's
        id is given. Name the record by one of them; pass ``None`` as
        ``memory_id`` to name it by ``record_id`` alone. The result's
        ``memory_id`` is the new version's id and its ``record_id`` the
        record's, which stays the same across updates.

        The record's review-by time stays as it is unless the call names
        it: ``review_by_ms`` sets or moves it (milliseconds since the Unix
        epoch) and ``clear_review_by=True`` clears it; naming both is
        refused before anything is sent. The record is updated first and its
        time second: the result's ``review_by_ms`` is the time the record
        holds after a call that set or moved it, and where the time could
        not be stored the update stands and ``review_by_not_stored`` says
        why (``review_by_not_stored_kind`` is the reason as a token).
        """
        if memory_id is None and record_id is None:
            raise ValueError("update_agent_memory needs a memory_id or a record_id")
        if review_by_ms is not None and clear_review_by:
            raise ValueError(
                "update_agent_memory takes a review_by_ms or clear_review_by, not both"
            )
        params: dict[str, Any] = {
            "identity": identity,
            "title": title,
            "body": body,
        }
        if memory_id is not None:
            params["memory_id"] = memory_id
        if record_id is not None:
            params["record_id"] = record_id
        if realm is not None:
            params["realm"] = realm
        if tags is not None:
            params["tags"] = list(tags)
        if review_by_ms is not None:
            params["review_by_ms"] = review_by_ms
        elif clear_review_by:
            params["review_by_ms"] = None
        raw = await self._runtime._rpc("meta/agent_memory/update", params)
        return AgentMemoryUpdateResult.from_dict(raw)

    async def manifest_agent_memory(
        self,
        identity: str,
        *,
        realm: str | None = None,
        tier: str | None = None,
        k: int | None = None,
    ) -> list[AgentMemoryRecordMeta]:
        """List durable memory record metadata (id/kind/title/description/
        age/rank — never bodies).

        ``tier`` is ``"working_set"`` (default; top-K ranked plus the
        recent/unranked slice) or ``"full"``; ``k`` bounds the working set.
        A row of a record that holds a review-by time carries it as
        ``review_by_ms``, and the rows of records past their time come after
        the others.
        """
        params: dict[str, Any] = {"identity": identity}
        if realm is not None:
            params["realm"] = realm
        if tier is not None:
            params["tier"] = tier
        if k is not None:
            params["k"] = k
        raw = await self._runtime._rpc("meta/agent_memory/manifest", params)
        return list(AgentMemoryManifestResult.from_dict(raw).records)

    async def pending_agent_memory_promotions(
        self,
        *,
        realm: str | None = None,
    ) -> list[PendingMemoryPromotion]:
        """List the promotions into shared memory that wait on a gate.

        A steward dream that judges a note fit for a mob's shared memory
        raises a gate; the promotion is committed only when the gate is
        approved (:meth:`gating_decide`, as the approver the gate names
        where it names one). Each entry carries the gate's id, the approver
        it names and its deadline, the steward's rationale and the source
        whole, oldest first. A timeout approves nothing.

        The sources and rationales are content agents wrote, possibly from
        sessions that read untrusted material: show them as data, and do
        not paste them into an agent's ordinary input.
        """
        params: dict[str, Any] = {}
        if realm is not None:
            params["realm"] = realm
        raw = await self._runtime._rpc("meta/agent_memory/pending_promotions", params)
        return list(PendingMemoryPromotionsResult.from_dict(raw).promotions)

    async def call_tool(
        self, module_id: str, tool: str, arguments: dict[str, Any] | None = None
    ) -> CallToolResult:
        """Call an MCP tool on a loaded module."""
        params: dict[str, Any] = {"module_id": module_id, "tool": tool}
        if arguments:
            params["arguments"] = arguments
        raw = await self._runtime._rpc("meta/call_tool", params)
        return CallToolResult.from_dict(raw)

    async def models_catalog(self) -> ModelsCatalogResult:
        """Return the curated model catalog with provider defaults."""
        raw = await self._runtime._rpc("meta/models/catalog")
        return ModelsCatalogResult.from_dict(raw)

    async def schedule_tools(self) -> ScheduleToolsResult:
        """Return the definitions of Meerkat's durable schedule tools.

        Static: the gateway answers ``meta/schedule/tools`` from Meerkat's own
        definitions, without a schedule store or host. Whether this gateway
        attached the tools is the ``schedule`` slot of the ``storage``
        summary. Raises ``ValueError`` on a malformed result.
        """
        raw = await self._runtime._rpc("meta/schedule/tools")
        return ScheduleToolsResult.from_dict(raw)

    async def storage_doctor(
        self,
        state_dir: str | None = None,
        identity: str | None = None,
    ) -> Any:
        """Run the read-only storage doctor over a Meta state directory.

        Returns the raw wire result: ``state_dir``, ``diagnosis`` (with
        ``findings`` and ``inventory``), and ``storage`` (the live H1/H2
        durability summary, or ``None``). ``state_dir`` is required until the
        gateway can report its own persistent state directory (Phase M2);
        omitting it raises ``CapabilityUnavailableError``. ``identity``
        narrows the continuity checkpoint census to one identity.
        """
        params: dict[str, Any] = {}
        if state_dir is not None:
            params["state_dir"] = state_dir
        if identity is not None:
            params["identity"] = identity
        return await self._runtime._rpc("meta/storage/doctor", params)

    async def tools_catalog(self) -> MobpackToolsCatalogResult:
        """Return the Meta tool catalog used by mobpack authoring."""
        raw = await self._runtime._rpc("meta/tools/catalog")
        return MobpackToolsCatalogResult.from_dict(raw)

    async def skills_catalog(self) -> MobpackSkillsCatalogResult:
        """Return the Meta skill realms used by mobpack authoring."""
        raw = await self._runtime._rpc("meta/skills/catalog")
        return MobpackSkillsCatalogResult.from_dict(raw)

    async def agent_definitions(self) -> MobpackAgentDefinitionsResult:
        """Return Meta-owned agent definitions for the Agent Editor."""
        raw = await self._runtime._rpc("meta/agent_definitions/list")
        return MobpackAgentDefinitionsResult.from_dict(raw)

    async def mobpack_templates(self) -> MobpackTemplatesResult:
        """Return blank and sample mobpack templates."""
        raw = await self._runtime._rpc("meta/mobpacks/templates")
        return MobpackTemplatesResult.from_dict(raw)

    async def mobpack_catalogs(self) -> MobpackCatalogsResult:
        """Return the composed Meta mobpack authoring catalog snapshot."""
        raw = await self._runtime._rpc("meta/mobpacks/catalogs")
        return MobpackCatalogsResult.from_dict(raw)

    async def mobpack_validate(
        self,
        document: dict[str, Any],
        *,
        rkat_validate: bool | None = None,
    ) -> MobpackValidationResult:
        """Validate a mobpack authoring document."""
        params: dict[str, Any] = {"document": document}
        if rkat_validate is not None:
            params["rkat_validate"] = rkat_validate
        raw = await self._runtime._rpc("meta/mobpacks/validate", params)
        return MobpackValidationResult.from_dict(raw)

    async def mobpack_source(self, document: dict[str, Any]) -> MobpackSourceResult:
        """Render the deployable source files (mob.toml etc.) for a document."""
        raw = await self._runtime._rpc("meta/mobpacks/source", {"document": document})
        return MobpackSourceResult.from_dict(raw)

    async def mobpack_export(self, document: dict[str, Any]) -> MobpackExportResult:
        """Export a mobpack document as a base64-encoded archive."""
        raw = await self._runtime._rpc("meta/mobpacks/export", {"document": document})
        return MobpackExportResult.from_dict(raw)

    async def mobpack_import(
        self,
        *,
        mob_toml: str | None = None,
        content_base64: str | None = None,
        document: dict[str, Any] | None = None,
        source_name: str | None = None,
    ) -> MobpackImportResult:
        """Import a mob.toml, mobpack archive, or editor document."""
        params: dict[str, Any] = {}
        if mob_toml is not None:
            params["mob_toml"] = mob_toml
        if content_base64 is not None:
            params["content_base64"] = content_base64
        if document is not None:
            params["document"] = document
        if source_name is not None:
            params["source_name"] = source_name
        raw = await self._runtime._rpc("meta/mobpacks/import", params)
        return MobpackImportResult.from_dict(raw)

    async def mobpack_list(self) -> MobpackDraftListResult:
        """List mobpack draft registry rows."""
        raw = await self._runtime._rpc("meta/mobpacks/list", {})
        return MobpackDraftListResult.from_dict(raw)

    async def mobpack_get(self, draft_id: str) -> MobpackDraftGetResult:
        """Fetch a single mobpack draft registry row by id."""
        raw = await self._runtime._rpc("meta/mobpacks/get", {"id": draft_id})
        return MobpackDraftGetResult.from_dict(raw)

    async def mobpack_create(
        self,
        *,
        template: str | None = None,
        name: str | None = None,
        trigger: str | None = None,
    ) -> MobpackDraftSaveResult:
        """Create a new mobpack draft from a starter template."""
        params: dict[str, Any] = {}
        if template is not None:
            params["template"] = template
        if name is not None:
            params["name"] = name
        if trigger is not None:
            params["trigger"] = trigger
        raw = await self._runtime._rpc("meta/mobpacks/create", params)
        return MobpackDraftSaveResult.from_dict(raw)

    async def mobpack_save(
        self,
        draft_id: str,
        document: dict[str, Any],
        *,
        validation: dict[str, Any] | None = None,
        stage: str | None = None,
        expected_revision: int | None = None,
        expected_etag: str | None = None,
    ) -> MobpackDraftSaveResult:
        """Save a mobpack draft, optionally guarded by revision/etag."""
        params: dict[str, Any] = {"id": draft_id, "document": document}
        if validation is not None:
            params["validation"] = validation
        if stage is not None:
            params["stage"] = stage
        if expected_revision is not None:
            params["expected_revision"] = expected_revision
        if expected_etag is not None:
            params["expected_etag"] = expected_etag
        raw = await self._runtime._rpc("meta/mobpacks/save", params)
        return MobpackDraftSaveResult.from_dict(raw)

    async def mobpack_delete(
        self,
        draft_id: str,
        *,
        expected_revision: int | None = None,
    ) -> MobpackDraftDeleteResult:
        """Delete a mobpack draft, optionally guarded by revision."""
        params: dict[str, Any] = {"id": draft_id}
        if expected_revision is not None:
            params["expected_revision"] = expected_revision
        raw = await self._runtime._rpc("meta/mobpacks/delete", params)
        return MobpackDraftDeleteResult.from_dict(raw)

    async def mobpack_undo(
        self,
        draft_id: str,
        *,
        expected_revision: int | None = None,
        expected_etag: str | None = None,
    ) -> MobpackDraftHistoryResult:
        """Step a mobpack draft one entry back in its undo history."""
        params: dict[str, Any] = {"id": draft_id}
        if expected_revision is not None:
            params["expected_revision"] = expected_revision
        if expected_etag is not None:
            params["expected_etag"] = expected_etag
        raw = await self._runtime._rpc("meta/mobpacks/undo", params)
        return MobpackDraftHistoryResult.from_dict(raw)

    async def mobpack_redo(
        self,
        draft_id: str,
        *,
        expected_revision: int | None = None,
        expected_etag: str | None = None,
    ) -> MobpackDraftHistoryResult:
        """Step a mobpack draft one entry forward in its redo history."""
        params: dict[str, Any] = {"id": draft_id}
        if expected_revision is not None:
            params["expected_revision"] = expected_revision
        if expected_etag is not None:
            params["expected_etag"] = expected_etag
        raw = await self._runtime._rpc("meta/mobpacks/redo", params)
        return MobpackDraftHistoryResult.from_dict(raw)

    async def mobpack_apply_operation(
        self,
        document: dict[str, Any],
        operation: dict[str, Any],
        *,
        expected_catalog_snapshot_id: str | None = None,
    ) -> MobpackApplyOperationResult:
        """Apply a structured authoring operation to a mobpack document."""
        params: dict[str, Any] = {"document": document, "operation": operation}
        if expected_catalog_snapshot_id is not None:
            params["expected_catalog_snapshot_id"] = expected_catalog_snapshot_id
        raw = await self._runtime._rpc("meta/mobpacks/apply_operation", params)
        return MobpackApplyOperationResult.from_dict(raw)

    async def mobpack_deploy_command(
        self, document: dict[str, Any]
    ) -> MobpackDeployCommandResult:
        """Preview the ``rkat mob run`` deploy command for a mobpack document."""
        raw = await self._runtime._rpc(
            "meta/mobpacks/deploy_command", {"document": document}
        )
        return MobpackDeployCommandResult.from_dict(raw)

    async def mobpack_deploy(
        self,
        document: dict[str, Any],
        *,
        execute: bool | None = None,
    ) -> MobpackDeployResult:
        """Plan (and optionally execute) a mobpack deploy on the host."""
        params: dict[str, Any] = {"document": document}
        if execute is not None:
            params["execute"] = execute
        raw = await self._runtime._rpc("meta/mobpacks/deploy", params)
        return MobpackDeployResult.from_dict(raw)

    async def session_store_bigquery(self, **kwargs: Any) -> Any:
        """Run a BigQuery session-store RPC operation."""
        return await self._runtime._rpc("meta/session_store/bigquery", kwargs)

    def tool_caller(self, module_id: str) -> ToolCaller:
        """Return a callable scoped to one MCP module.

        Usage::

            gmail = mob_handle.tool_caller("google-workspace")
            messages = await gmail("gmail_search", query="is:unread")
        """
        return ToolCaller(self, module_id)

    # -----------------------------------------------------------------
    # Primary API — comms, observation, control plane
    # -----------------------------------------------------------------

    async def ensure_member(
        self, member_id: str, role: str, **kwargs: Any
    ) -> MemberSnapshot:
        """Ensure a mob member exists, spawning it if missing.

        Idempotent — returns the member snapshot whether it was just spawned
        or already existed. Use before ``send()`` when handling first contact
        from an unknown user (e.g. new Slack DM).

        Args:
            member_id: Agent identity for the member.
            role: Role (profile name from mob.toml) to spawn with.
            **kwargs: Optional fields (labels, context, resume_session_id,
                      additional_instructions).
        """
        params: dict[str, Any] = {"role": role, "agent_identity": member_id}
        if "labels" in kwargs:
            params["labels"] = kwargs["labels"]
        if "context" in kwargs:
            params["context"] = kwargs["context"]
        if "resume_session_id" in kwargs:
            params["resume_session_id"] = kwargs["resume_session_id"]
        if "additional_instructions" in kwargs:
            params["additional_instructions"] = kwargs["additional_instructions"]
        raw = await self._runtime._rpc("meta/ensure_member", params)
        return MemberSnapshot.from_dict(raw)

    async def find_members(
        self, label_key: str, label_value: str
    ) -> list[MemberSnapshot]:
        """Find members matching a label key-value pair.

        Example::

            # Find all initiative agents
            initiatives = await handle.find_members("agent_type", "initiative")

            # Find the agent for a specific owner
            agents = await handle.find_members("owner_id", "user-123")
            if agents:
                agent_identity = agents[0].agent_identity
        """
        raw = await self._runtime._rpc(
            "meta/find_members",
            {"label_key": label_key, "label_value": label_value},
        )
        if isinstance(raw, list):
            return [MemberSnapshot.from_dict(m) for m in raw]
        return []

    async def rediscover(self) -> RediscoverReport | None:
        """Reset the mob and re-run discovery + edge reconciliation.

        Sequence: reset mob (retire all, clear state) → re-run Discovery →
        spawn discovered members → reconcile edges.

        Returns ``None`` if no Discovery was configured on the builder.

        Use for "nuke everything and start fresh" scenarios — e.g. a config
        reload, admin reset command, or recovery from a bad state.
        """
        raw = await self._runtime._rpc("meta/rediscover")
        if isinstance(raw, dict) and "status" in raw:
            return None
        return RediscoverReport.from_dict(raw)

    async def reconcile_edges(self) -> ReconcileEdgesReport:
        """Reconcile dynamic peer wiring and report the targeted pairs and changes.

        ``desired_edges`` is not a list of all live connections. On a classic
        gateway, each successful worker-plane ensure reconciles declared wiring
        regardless of spawn order. The definition policy unwires only edges it
        wired itself; it does not claim a pair already wired by the host.
        On an identity-first gateway, the dynamic input comes from the host
        topology provider (or the identity runtime’s current desired edges)
        together with operator topology changes. It can be empty even when
        members are connected by ``role_wiring``. Read ``wired_to`` from
        the member snapshot returned by ``await handle.get_member(member_id)``
        for the recorded peers.
        """
        raw = await self._runtime._rpc("meta/reconcile_edges")
        return ReconcileEdgesReport.from_dict(raw)

    async def send(
        self,
        member_id: str,
        message: str | None = None,
        *,
        content: list[dict[str, Any]] | None = None,
        attachments: list[Any] | None = None,
        handling_mode: str | None = None,
        member_mob_id: str | None = None,
    ) -> SendMessageResult:
        """Send a message to a mob member and return the accepting session.

        Args:
            member_id: Target member ID.
            member_mob_id: The mob the member sits in, when that is a mob a
                member of this mob made with its own tools (``mob_create``):
                the members such tools seat sit there. A mob no member of
                this mob made is refused (``foreign_mob_target``). It does
                not combine with ``attachments``: the upload door takes
                no member's mob, so the two together raise ``ValueError``
                before anything is sent.
            message: Plain text message (simple path).
            content: Multimodal content blocks, e.g.
                ``[{"type": "text", "text": "describe this"},
                  {"type": "image", "media_type": "image/png",
                   "source": "inline", "data": "<base64>"}]``

        Either ``message`` or ``content`` must be provided. If both are given,
        ``content`` takes precedence so multimodal callers are not shadowed by
        stale text.
        """
        if member_mob_id is not None and attachments:
            raise ValueError(
                "attachments and member_mob_id cannot be sent together: "
                "the upload door takes no member's mob"
            )
        params: dict[str, Any] = {"member_id": member_id}
        if member_mob_id is not None:
            params["member_mob_id"] = member_mob_id
        if handling_mode is not None:
            params["handling_mode"] = handling_mode
        uploads = [_normalize_upload_item(item, idx) for idx, item in enumerate(attachments or [])]
        if content is not None:
            blocks: list[dict[str, Any]] = list(content)
        elif message is not None:
            blocks = [{"type": "text", "text": message}] if uploads else []
            if not uploads:
                params["message"] = message
        else:
            if not uploads:
                raise ValueError("message, content, or attachments must be provided")
            blocks = []
        if uploads:
            for idx, (_data, media_type, _filename) in enumerate(uploads):
                blocks.append(
                    {
                        "type": "image_upload",
                        "upload_id": f"upload-{idx + 1}",
                        "media_type": media_type,
                    }
                )
            params["content"] = blocks
            raw = await self._multipart_rpc("meta/send_message", params, uploads)
        else:
            raw = await self._runtime._rpc("meta/send_message", params)
        return SendMessageResult.from_dict(raw)

    async def get_blob(self, blob_id: str) -> dict[str, Any]:
        """Fetch a blob through the JSON-RPC compatibility boundary.

        The returned ``data`` field is base64 because JSON-RPC is not binary;
        Meta stores and serves the blob internally as raw bytes.
        """
        raw = await self._runtime._rpc("meta/blob/get", {"blob_id": blob_id})
        return raw if isinstance(raw, dict) else {}

    async def upload_blob(
        self,
        file: bytes | bytearray | memoryview | str | Path,
        *,
        media_type: str | None = None,
        filename: str | None = None,
    ) -> dict[str, Any]:
        """Upload one image blob through the multipart console route.

        Returns ``{"blob_id", "media_type", "size"}``.
        """
        data, resolved_media_type, resolved_filename = _read_upload_source(
            file,
            media_type=media_type,
            filename=filename,
        )
        raw = await self._multipart_rpc(
            "meta/blob/upload",
            {
                "upload": {
                    "type": "image_upload",
                    "upload_id": "upload-1",
                    "media_type": resolved_media_type,
                }
            },
            [(data, resolved_media_type, resolved_filename)],
        )
        return raw if isinstance(raw, dict) else {}

    async def _multipart_rpc(
        self,
        method: str,
        params: dict[str, Any],
        uploads: list[tuple[bytes, str, str]],
    ) -> Any:
        base = self._runtime.rust_http_base_url
        if not base:
            raise NotConnectedError(
                "multipart RPC requires rust_http_base_url; start the gateway or call "
                "runtime.set_rust_http_base('http://127.0.0.1:8081')"
            )
        if isinstance(self._runtime, _MobView):
            params = await self._runtime._addressed(method, params)
        request_id = _next_request_id(method)
        payload = _rpc_request(request_id, method, params)
        boundary = f"meta-{uuid.uuid4().hex}"
        body = self._encode_multipart_body(boundary, payload, uploads)
        req = urllib_request.Request(
            base.rstrip("/") + "/console/rpc/multipart",
            data=body,
            method="POST",
            headers={
                "content-type": f"multipart/form-data; boundary={boundary}",
                "accept": "application/json",
            },
        )
        try:
            response_text = await asyncio.to_thread(self._post_multipart_request, req)
        except HTTPError as exc:
            response_text = exc.read().decode("utf-8", errors="replace")
            raise TransportError(
                f"multipart RPC failed (status={exc.code}): {response_text}"
            ) from exc
        except URLError as exc:
            raise TransportError(f"multipart RPC failed: {exc.reason}") from exc
        response = json.loads(response_text)
        if "error" in response:
            raise _rpc_error_from_payload(
                response["error"], request_id=request_id, method=method
            )
        return response.get("result")

    @staticmethod
    def _encode_multipart_body(
        boundary: str,
        payload: dict[str, Any],
        uploads: list[tuple[bytes, str, str]],
    ) -> bytes:
        lines: list[bytes] = []

        def add(value: str | bytes) -> None:
            lines.append(value if isinstance(value, bytes) else value.encode("utf-8"))

        add(f"--{boundary}\r\n")
        add('Content-Disposition: form-data; name="payload"\r\n')
        add("Content-Type: application/json\r\n\r\n")
        add(json.dumps(payload))
        add("\r\n")
        for idx, (data, media_type, filename) in enumerate(uploads):
            upload_id = f"upload-{idx + 1}"
            safe_filename = filename.replace('"', "")
            add(f"--{boundary}\r\n")
            add(
                f'Content-Disposition: form-data; name="file:{upload_id}"; '
                f'filename="{safe_filename}"\r\n'
            )
            add(f"Content-Type: {media_type}\r\n\r\n")
            add(data)
            add("\r\n")
        add(f"--{boundary}--\r\n")
        return b"".join(lines)

    @staticmethod
    def _post_multipart_request(req: urllib_request.Request) -> str:
        with urllib_request.urlopen(req, timeout=60) as response:
            return response.read().decode("utf-8")

    async def query_events(
        self,
        *,
        since_ms: int | None = None,
        until_ms: int | None = None,
        member_id: str | None = None,
        event_types: list[str] | None = None,
        limit: int | None = None,
        after_seq: int | None = None,
        mob_id: str | None = None,
        require_complete: bool = False,
    ) -> list[PersistedEvent]:
        """Query persisted operational events from the event log.

        ``mob_id`` names the mob whose events are read, as
        :meth:`query_mob_events` takes it in its query: the value you pass
        is sent as given; without one the handle of a named mob sends its
        own id, and the handle of the launch's own mob names no mob.

        A query that names a mob needs the gateway's ``mob_addressing``
        feature capability, on the handle of the launch's own mob too: an
        earlier gateway would answer it without an error and for its own
        mob, so without the capability the call raises
        :class:`CapabilityUnavailableError` and the query is not sent. A
        query that names no mob on that handle reads no capability.

        **Paging.** ``after_seq`` is the cursor: pass the ``seq`` of the last
        row you read and the rows after it are returned in ``seq`` order.
        The log keeps its newest rows within its limits (see
        :mod:`meerkat_meta.config.event_log`), so a reader can fall behind
        the rows kept. It is then told, never answered short: a query whose
        ``after_seq`` is 1 or more raises
        :class:`EventLogHistoryTrimmedError` when a row it could have
        selected was dropped after that cursor, and
        :class:`EventLogCursorAheadError` when the cursor is past the newest
        row (a cursor kept from a gateway process that has since stopped).
        Both are :class:`EventLogCursorRefusedError`; its
        ``resume_after_seq`` is the cursor the gateway names to read on
        with: pass it as the next query's ``after_seq`` (``None`` sends no
        cursor), and that query is answered. A reader of a mob, a member or
        event types that lost no row is not refused while other rows are
        dropped.

        **From the start.** A query with no ``after_seq`` (or with 0) is
        answered the rows the log holds, whether or not older rows were
        dropped. Pass ``require_complete=True`` when the answer must hold
        the selection from its first row on, to sum it for one: the query
        then raises :class:`EventLogHistoryTrimmedError` (``after_seq`` 0)
        when rows of its selection were dropped. A gateway without the
        ``event_log_retention`` feature capability ignores the key, and it
        keeps every event, so its answer is complete.

        Returns an empty list if no event log is configured, so an empty
        result does not show that no event happened.
        """
        from .types import EventQuery, PersistedEvent
        if not isinstance(require_complete, bool):
            raise TypeError("require_complete must be a bool")
        if mob_id is not None and not isinstance(self._runtime, _MobView):
            # A named handle asks through its view; the launch's handle asks here.
            await self._runtime._require_feature(
                MOB_ADDRESSING, method="meta/query_events", without=_WITHOUT_MOB_ADDRESSING
            )
        query = EventQuery(
            since_ms=since_ms,
            until_ms=until_ms,
            member_id=member_id,
            mob_id=mob_id,
            event_types=event_types or [],
            limit=limit,
            after_seq=after_seq,
        )
        params = query.to_dict()
        if require_complete:
            params["require_complete"] = True
        raw = await self._runtime._rpc("meta/query_events", params)
        events = raw
        if isinstance(raw, dict) and raw.get("status") == "no_event_log_configured":
            events = raw.get("events", [])
        if isinstance(events, list):
            return [PersistedEvent.from_dict(e) for e in events]
        return []

    async def query_mob_events(
        self,
        query: "EventQuery | dict[str, Any] | None" = None,
    ) -> list[MobStructuralEvent]:
        """Query structural mob events from the meerkat ledger.

        Returns events matching ``query``. Pass the highest seen
        ``cursor`` as ``EventQuery.after_seq`` to paginate. Without
        ``after_seq`` the call returns the latest matching events
        (default ``limit = 256``).

        Raises :class:`MobEventsStaleError` when ``after_seq`` is past
        the current ledger frontier; the exception carries
        ``after_cursor`` and ``latest_cursor`` so callers can rewind.
        """
        from .types import EventQuery, MobStructuralEvent
        if query is None:
            params: dict[str, Any] = {}
        elif isinstance(query, EventQuery):
            params = query.to_dict()
        elif isinstance(query, dict):
            params = dict(query)
        else:
            raise TypeError(f"unsupported query type: {type(query).__name__}")
        try:
            raw = await self._runtime._rpc("meta/mob_events/query", params)
        except RpcError as err:
            if err.code == MOB_EVENTS_STALE_CURSOR_CODE:
                raise MobEventsStaleError.from_rpc_error(err) from err
            raise
        events: list[Any] = []
        if isinstance(raw, dict):
            maybe = raw.get("events")
            if isinstance(maybe, list):
                events = maybe
        elif isinstance(raw, list):
            events = raw
        return [MobStructuralEvent.from_dict(e) for e in events if isinstance(e, dict)]

    async def subscribe_mob_events(
        self,
        query: "EventQuery | dict[str, Any] | None" = None,
    ) -> AsyncIterator[MobStructuralEvent]:
        """Replay structural mob events as an async iterator.

        Returns an async iterator over the snapshot frame returned by
        ``meta/mob_events/subscribe``. Live tailing for production
        streaming uses the SSE bridge at ``/meta/mob_events/stream``;
        this method is the JSON-RPC snapshot equivalent of
        :meth:`query_mob_events` for clients that prefer an iterator.

        Raises :class:`MobEventsStaleError` when ``after_seq`` is past
        the current ledger frontier.
        """
        from .types import EventQuery, MobStructuralEvent
        if query is None:
            params: dict[str, Any] = {}
        elif isinstance(query, EventQuery):
            params = query.to_dict()
        elif isinstance(query, dict):
            params = dict(query)
        else:
            raise TypeError(f"unsupported query type: {type(query).__name__}")
        try:
            raw = await self._runtime._rpc("meta/mob_events/subscribe", params)
        except RpcError as err:
            if err.code == MOB_EVENTS_STALE_CURSOR_CODE:
                raise MobEventsStaleError.from_rpc_error(err) from err
            raise
        events: list[Any] = []
        if isinstance(raw, dict):
            maybe = raw.get("events")
            if isinstance(maybe, list):
                events = maybe
        elif isinstance(raw, list):
            # Wire shape parity with `query_mob_events`: a server that
            # returns a bare list (older gateway, future shape change)
            # must still yield events instead of silently dropping them.
            events = raw
        for entry in events:
            if isinstance(entry, dict):
                yield MobStructuralEvent.from_dict(entry)

    # -----------------------------------------------------------------
    # Roster — member lifecycle
    # -----------------------------------------------------------------

    async def list_members(self) -> list[MemberSnapshot]:
        """List all members in the mob roster (active + retiring)."""
        raw = await self._runtime._rpc("meta/list_members")
        if isinstance(raw, list):
            return [MemberSnapshot.from_dict(m) for m in raw]
        return []

    async def get_member(self, member_id: str) -> MemberSnapshot:
        """Get a single member snapshot by ID. Raises RpcError if not found."""
        raw = await self._runtime._rpc("meta/get_member", {"member_id": member_id})
        return MemberSnapshot.from_dict(raw)

    async def retire_member(self, member_id: str) -> None:
        """Retire a member (transition to retiring state)."""
        await self._runtime._rpc("meta/retire_member", {"member_id": member_id})

    async def release_member(
        self,
        member_id: str,
        *,
        member_mob_id: str | None = None,
        expected_session_id: str | None = None,
    ) -> MemberReleaseResult:
        """Release a plain mob member (``meta/release_member``).

        The host closes the member's live session while it is idle. The
        member stays seated on the same session at the same generation, and
        its next delivery wakes it there with its history. This is how a host
        recovers a member whose sends are refused because the member that
        seated it was retired or released (``RpcError.data["kind"] ==
        "member_operation_owner_ended"``): release it, then send its work
        again.

        A refusal is an :class:`RpcError` that keeps the host's typed
        ``data``: ``mob_lifecycle_operation_pending`` with ``retryable`` and
        ``authority_retained`` true while the member has work in flight (call
        again when it is idle), and ``release_member_long_term_agent`` for a
        long-term agent, which is released by ``retire``.

        ``member_mob_id`` names the mob the member sits in when that is a mob
        a member of this mob made with its own tools (``mob_create``): the
        members such tools seat sit there, and no request reaches them by
        ``mob_id``. A mob no member of this mob made is refused
        (``foreign_mob_target``).

        ``expected_session_id`` makes the release conditional: the member is
        released only while it is on exactly that session. When it is not
        (another member holds the name now, or nobody does), the call
        releases nobody and does nothing else, and answers ``release ==
        "stale"``. A match is a release in its own right, not evidence of an
        earlier one. A refusal of such a release is never a reason to ask
        again without ``expected_session_id``: that would release whoever
        holds the name.
        """
        params: dict[str, Any] = {"member_id": member_id}
        if member_mob_id is not None:
            params["member_mob_id"] = member_mob_id
        if expected_session_id is not None:
            params["expected_session_id"] = expected_session_id
        raw = await self._runtime._rpc("meta/release_member", params)
        return MemberReleaseResult.from_dict(raw if isinstance(raw, dict) else {})

    async def respawn_member(self, member_id: str) -> None:
        """Respawn a member (replace with fresh instance).

        On an identity-first gateway this is DESTRUCTIVE: the member starts
        a fresh session under an advanced generation. To clear a
        durability-degraded member without losing its transcript use
        :meth:`reload_member`.
        """
        await self._runtime._rpc("meta/respawn_member", {"member_id": member_id})

    async def reload_member(self, member_id: str) -> MemberReloadResult:
        """Non-destructive cold reload of an identity's live member.

        Same identity, same durable session id, same generation:
        the live runtime registration is discarded and the same session is
        re-materialized from durable truth. This is the repair for a member
        whose sends fail with the reload-required class (meerkat's
        ``RecoveryRepairBlocked``). Identity-first gateways only.
        """
        raw = await self._runtime._rpc("meta/reload_member", {"member_id": member_id})
        return MemberReloadResult.from_dict(raw if isinstance(raw, dict) else {})

    async def member_health(self, member_id: str) -> MemberHealth:
        """Lifecycle and delivery health for one identity, read in-process.

        Unlike :meth:`member_status` this never crosses the mob actor loop,
        so it answers while the loop is stalled and reports the open
        ``stall_id`` and the last delivery error class.
        """
        raw = await self._runtime._rpc("meta/member_health", {"member_id": member_id})
        return MemberHealth.from_dict(raw if isinstance(raw, dict) else {})

    # -----------------------------------------------------------------
    # Routing — route management
    # -----------------------------------------------------------------

    async def list_routes(self) -> list[RuntimeRouteResult]:
        """List all configured runtime routes."""
        raw = await self._runtime._rpc("meta/routing/routes/list")
        routes = raw.get("routes", []) if isinstance(raw, dict) else []
        return [RuntimeRouteResult.from_dict(r) for r in routes]

    async def add_route(
        self,
        route_key: str,
        recipient: str,
        sink: str,
        target_module: str,
        channel: str | None = None,
    ) -> RuntimeRouteResult:
        """Add or update a route. Overwrites on duplicate route_key."""
        params: dict[str, Any] = {
            "route_key": route_key,
            "recipient": recipient,
            "sink": sink,
            "target_module": target_module,
        }
        if channel is not None:
            params["channel"] = channel
        raw = await self._runtime._rpc("meta/routing/routes/add", params)
        route_data = raw.get("route", raw) if isinstance(raw, dict) else raw
        return RuntimeRouteResult.from_dict(route_data)

    async def delete_route(self, route_key: str) -> RuntimeRouteResult:
        """Delete a route by key. Returns the deleted route."""
        raw = await self._runtime._rpc("meta/routing/routes/delete", {"route_key": route_key})
        deleted_data = raw.get("deleted", raw) if isinstance(raw, dict) else raw
        return RuntimeRouteResult.from_dict(deleted_data)

    # -----------------------------------------------------------------
    # Delivery — history
    # -----------------------------------------------------------------

    async def delivery_history(
        self,
        recipient: str | None = None,
        sink: str | None = None,
        limit: int = 20,
    ) -> DeliveryHistoryResult:
        """Query delivery history with optional recipient/sink filters."""
        params: dict[str, Any] = {"limit": limit}
        if recipient is not None:
            params["recipient"] = recipient
        if sink is not None:
            params["sink"] = sink
        raw = await self._runtime._rpc("meta/delivery/history", params)
        return DeliveryHistoryResult.from_dict(raw)

    # -----------------------------------------------------------------
    # Gating — policy enforcement
    # -----------------------------------------------------------------

    async def gating_evaluate(
        self,
        action: str,
        actor_id: str,
        **kwargs: Any,
    ) -> GatingEvaluateResult:
        """Evaluate an action against configured gating policies."""
        params: dict[str, Any] = {"action": action, "actor_id": actor_id, **kwargs}
        raw = await self._runtime._rpc(GatingMethod.EVALUATE, params)
        return GatingEvaluateResult.from_dict(raw)

    async def gating_pending(self) -> list[GatingPendingEntry]:
        """List gating decisions awaiting approval."""
        raw = await self._runtime._rpc(GatingMethod.PENDING)
        entries = raw.get("pending", []) if isinstance(raw, dict) else []
        return [GatingPendingEntry.from_dict(e) for e in entries]

    async def gating_decide(
        self,
        pending_id: str,
        decision: str,
        approver_id: str,
        **kwargs: Any,
    ) -> GatingDecisionResult:
        """Approve or reject a pending gating action.

        A request that names an approver takes that approver's decision
        only. A decision made as another id is refused with an
        :class:`RpcError` whose ``data`` is ``{"kind": "approver_mismatch"}``:
        tell the refusal apart by that kind, not by the message.
        """
        params: dict[str, Any] = {
            "pending_id": pending_id,
            "decision": decision,
            "approver_id": approver_id,
            **kwargs,
        }
        raw = await self._runtime._rpc(GatingMethod.DECIDE, params)
        return GatingDecisionResult.from_dict(raw)

    async def gating_withdraw(
        self,
        pending_id: str,
        reason: str | None = None,
    ) -> GatingWithdrawResult:
        """Withdraw a pending request this host minted (``meta/gating/withdraw``).

        Not a decision: the request leaves the queue with no approver, its
        audit records ``request_withdrawn`` and nothing runs. An escalated
        request is followed along its escalations to the live successor,
        which is withdrawn; the result's ``pending_id`` names the id actually
        withdrawn. A request that was already decided, timed out or withdrawn
        (or whose escalation chain ended so) answers an unknown id. The owner
        retains each ID while the chain is open. For an old snapshot with
        missing escalation records, use the current pending ID. If the
        commit is unconfirmed, refresh pending requests before retrying.
        """
        params: dict[str, Any] = {"pending_id": pending_id}
        if reason is not None:
            params["reason"] = reason
        raw = await self._runtime._rpc(GatingMethod.WITHDRAW, params)
        return GatingWithdrawResult.from_dict(raw)

    async def gating_questions(self) -> list[GatingQuestionSet]:
        """List the open question sets agents asked with ``ask_user``
        (``meta/gating/questions``), soonest deadline first.

        A question set is not part of :meth:`gating_pending`. Answer one with
        :meth:`gating_answer` or dismiss it with :meth:`gating_dismiss`; a set
        nobody answers ends ``timed_out`` at its deadline.
        """
        raw = await self._runtime._rpc(GatingMethod.QUESTIONS)
        entries = raw.get("question_sets", []) if isinstance(raw, dict) else []
        return [GatingQuestionSet.from_dict(e) for e in entries]

    async def gating_answer(
        self,
        pending_id: str,
        *,
        approver_id: str,
        presented_digest: str,
        answers: Sequence[GatingQuestionAnswer | Mapping[str, Any]],
    ) -> GatingQuestionSetResult:
        """Answer an open question set (``meta/gating/decide`` with
        ``answers``); the asking agent then receives the typed answers.

        ``presented_digest`` is the set's ``subject_digest``. ``answers``
        holds one entry per answered question, a :class:`GatingQuestionAnswer`
        or its wire form ``{"question_id", "answer"}``; at least one is
        needed, and a question left out reaches the agent as ``unanswered``.
        The gateway refuses a set that is no longer open as invalid params.
        A request for an open set that is at fault in one field raises
        :class:`DecisionFieldInvalidError`, which names the field (for one
        answer, the question it answers) and the rule it breaks: nothing
        was decided, and the same ``pending_id`` takes the corrected
        request.
        """
        wire_answers = [
            answer.to_wire() if isinstance(answer, GatingQuestionAnswer) else dict(answer)
            for answer in answers
        ]
        if not wire_answers:
            raise ValueError("gating_answer needs at least one answer")
        raw = await self._runtime._rpc(
            GatingMethod.DECIDE,
            {
                "pending_id": pending_id,
                "decision": GatingDecision.APPROVE.value,
                "approver_id": approver_id,
                "presented_digest": presented_digest,
                "answers": wire_answers,
            },
        )
        return GatingQuestionSetResult.from_dict(raw)

    async def gating_dismiss(
        self,
        pending_id: str,
        *,
        approver_id: str,
        presented_digest: str,
    ) -> GatingQuestionSetResult:
        """Dismiss an open question set (``meta/gating/decide`` with
        ``reject``): the asking agent is told no answer is coming.

        ``presented_digest`` is the set's ``subject_digest``.
        """
        raw = await self._runtime._rpc(
            GatingMethod.DECIDE,
            {
                "pending_id": pending_id,
                "decision": GatingDecision.REJECT.value,
                "approver_id": approver_id,
                "presented_digest": presented_digest,
            },
        )
        return GatingQuestionSetResult.from_dict(raw)

    async def gating_alerts(self) -> list[GatingAlert]:
        """List the open alerts agents raised with ``alert_user``
        (``meta/gating/alerts``).

        An alert is not part of :meth:`gating_pending` and not part of
        :meth:`gating_questions`. Acknowledge one with
        :meth:`gating_acknowledge`; an alert nobody acknowledges ends
        ``timed_out`` at its deadline. A gateway older than alerts answers
        method not found.
        """
        raw = await self._runtime._rpc(GatingMethod.ALERTS)
        entries = raw.get("alerts", []) if isinstance(raw, dict) else []
        return [GatingAlert.from_dict(e) for e in entries]

    async def gating_acknowledge(
        self,
        pending_id: str,
        *,
        approver_id: str,
        presented_digest: str,
    ) -> GatingAlertResult:
        """Acknowledge an open alert (``meta/gating/decide`` with
        ``approve`` and nothing to answer): the agent that raised it is then
        told once that the alert was acknowledged and when, never by whom.

        ``presented_digest`` is the alert's ``subject_digest``. An alert
        takes no other decision: there is no call that rejects one. The
        gateway refuses an alert that is no longer open as invalid params,
        and a request for an open alert that is at fault in one field with
        :class:`DecisionFieldInvalidError`.
        """
        raw = await self._runtime._rpc(
            GatingMethod.DECIDE,
            {
                "pending_id": pending_id,
                "decision": GatingDecision.APPROVE.value,
                "approver_id": approver_id,
                "presented_digest": presented_digest,
            },
        )
        return GatingAlertResult.from_dict(raw)

    async def gating_audit(self, limit: int = 100) -> list[GatingAuditEntry]:
        """Read recent entries. Use gating_audit_page for resumable reads."""
        return (await self.gating_audit_page(limit)).entries

    async def gating_audit_page(
        self, limit: int = 100, *, after_audit_id: str | None = None
    ) -> GatingAuditPage:
        """Read a page with the gateway cursor, retention and gap signal."""
        params: dict[str, Any] = {"limit": limit}
        if after_audit_id is not None:
            params["after_audit_id"] = after_audit_id
        raw = await self._runtime._rpc(GatingMethod.AUDIT, params)
        return GatingAuditPage(
            entries=[GatingAuditEntry.from_dict(e) for e in raw.get("entries", [])],
            next_cursor=raw.get("next_cursor"),
            gap=raw.get("gap", True),
            retention=raw.get("retention", "unknown"),
        )

    # -----------------------------------------------------------------
    # Durable decisions (the stdio host's `meta/decisions/*`)
    # -----------------------------------------------------------------

    async def decisions_list(
        self,
        *,
        kind: str | None = None,
        phase: str | None = None,
        approver_id: str | None = None,
        requester: str | None = None,
        after: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """One page of durable decisions, in decision id order.

        Before the gateway answers, it writes one ``meta/decisions/notice``
        for each open decision of the page that no list on this connection
        has noticed yet (see :meth:`MetaRuntime.on_decision_notice`), and presents
        to the stdio operator those the approver map lets it decide. The
        answer carries ``decisions``, ``statuses``, ``unreadable`` and
        ``next_after``.
        """
        params: dict[str, Any] = {}
        for name, value in (
            ("kind", kind),
            ("phase", phase),
            ("approver_id", approver_id),
            ("requester", requester),
            ("after", after),
            ("limit", limit),
        ):
            if value is not None:
                params[name] = value
        return await self._runtime._rpc("meta/decisions/list", params)

    async def decisions_get(
        self, decision_id: str, *, include_request: bool = False
    ) -> dict[str, Any]:
        """One durable decision (``{"decision": ...}``), with its held
        request when ``include_request``."""
        params: dict[str, Any] = {"decision_id": decision_id}
        if include_request:
            params["include_request"] = True
        return await self._runtime._rpc("meta/decisions/get", params)

    async def decisions_rendering(
        self, decision_id: str, *, max_part_bytes: int | None = None
    ) -> dict[str, Any]:
        """A decision's one canonical rendering and its parts for
        ``max_part_bytes`` (one part when absent)."""
        params: dict[str, Any] = {"decision_id": decision_id}
        if max_part_bytes is not None:
            params["max_part_bytes"] = max_part_bytes
        return await self._runtime._rpc("meta/decisions/rendering", params)

    async def decisions_present(
        self, decision_id: str, presentation: DecisionPresentation | Mapping[str, Any]
    ) -> dict[str, Any]:
        """Record what the host presenter showed on its channel: the
        audience, the subject digest, the parts shown, the channel and
        message references, and the host clock reading ``at_ms``.

        ``presentation`` is a :class:`DecisionPresentation`, which was
        checked when it was built, or a mapping in the gateway's own request
        shape, which is sent as it is and read by the gateway alone."""
        return await self._runtime._rpc(
            "meta/decisions/present",
            {
                "decision_id": decision_id,
                "presentation": (
                    presentation.to_dict()
                    if isinstance(presentation, DecisionPresentation)
                    else dict(presentation)
                ),
            },
        )

    async def decisions_withdraw(self, decision_id: str) -> dict[str, Any]:
        """Withdraw an open decision as the host."""
        return await self._runtime._rpc(
            "meta/decisions/withdraw", {"decision_id": decision_id}
        )

    async def decisions_decide(
        self,
        decision_id: str,
        *,
        approve: bool,
        presented_digest: str,
        reason: str | None = None,
        attestation: DecisionAttestation | None = None,
    ) -> dict[str, Any]:
        """Decide an open decision.

        Without ``attestation`` the stdio operator decides, eligible only for
        a decision the gateway presented to it on this connection. With one,
        a declared decision ingress attests the person who decided. Refused
        while this SDK serves a host tool callback
        (:class:`~meerkat_meta.errors.DecideInsideToolCallbackError`): an
        agent's tool call never decides.
        """
        _refuse_inside_tool_callback()
        params: dict[str, Any] = {
            "decision_id": decision_id,
            "approve": approve,
            "presented_digest": presented_digest,
        }
        if reason is not None:
            params["reason"] = reason
        if attestation is not None:
            params["attestation"] = attestation.to_dict()
        return await self._runtime._rpc("meta/decisions/decide", params)

    # -----------------------------------------------------------------
    # Memory — store management
    # -----------------------------------------------------------------

    async def memory_stores(self) -> list[MemoryStoreInfo]:
        """List available memory stores with record counts."""
        raw = await self._runtime._rpc("meta/memory/stores")
        stores = raw.get("stores", []) if isinstance(raw, dict) else []
        return [MemoryStoreInfo.from_dict(s) for s in stores]

    async def memory_index(
        self,
        entity: str,
        topic: str,
        store: str,
        **kwargs: Any,
    ) -> MemoryIndexResult:
        """Index an assertion into a memory store."""
        params: dict[str, Any] = {
            "entity": entity,
            "topic": topic,
            "store": store,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/memory/index", params)
        return MemoryIndexResult.from_dict(raw)

    # -----------------------------------------------------------------
    # WorkGraph — collaborative work-item graph
    # -----------------------------------------------------------------

    async def workgraph_snapshot(self, **kwargs: Any) -> WorkGraphSnapshotResult:
        """Return a full WorkGraph snapshot (items, edges, attention, ready ids)."""
        raw = await self._runtime._rpc("meta/workgraph/snapshot", dict(kwargs))
        return WorkGraphSnapshotResult.from_dict(raw)

    async def workgraph_list(self, **kwargs: Any) -> WorkGraphItemsResult:
        """List WorkGraph items matching the given filter."""
        raw = await self._runtime._rpc("meta/workgraph/list", dict(kwargs))
        return WorkGraphItemsResult.from_dict(raw)

    async def workgraph_get(self, id: str, **kwargs: Any) -> WorkGraphItem:
        """Fetch a single WorkGraph item by id."""
        params: dict[str, Any] = {"id": id, **kwargs}
        raw = await self._runtime._rpc("meta/workgraph/get", params)
        item_data = raw.get("item", raw) if isinstance(raw, dict) else raw
        return WorkGraphItem.from_dict(item_data)

    async def workgraph_ready(self, **kwargs: Any) -> WorkGraphItemsResult:
        """List WorkGraph items that are ready to claim (no unresolved blockers)."""
        raw = await self._runtime._rpc("meta/workgraph/ready", dict(kwargs))
        return WorkGraphItemsResult.from_dict(raw)

    async def workgraph_events(self, **kwargs: Any) -> list[WorkGraphEventEntry]:
        """Query the WorkGraph event log."""
        raw = await self._runtime._rpc("meta/workgraph/events", dict(kwargs))
        events = raw.get("events", []) if isinstance(raw, dict) else []
        return [WorkGraphEventEntry.from_dict(e) for e in events]

    async def workgraph_attention_list(
        self, **kwargs: Any
    ) -> list[WorkGraphAttentionBinding]:
        """List attention bindings matching the given filter."""
        raw = await self._runtime._rpc("meta/workgraph/attention/list", dict(kwargs))
        bindings = raw.get("attention", []) if isinstance(raw, dict) else []
        return [WorkGraphAttentionBinding.from_dict(b) for b in bindings]

    async def workgraph_goal_status(
        self, binding_id: str, **kwargs: Any
    ) -> WorkGraphGoalResult:
        """Fetch the goal work item + attention binding for a binding id."""
        params: dict[str, Any] = {"binding_id": binding_id, **kwargs}
        raw = await self._runtime._rpc("meta/workgraph/goal/status", params)
        return WorkGraphGoalResult.from_dict(raw)

    async def workgraph_create(self, title: str, **kwargs: Any) -> WorkGraphItem:
        """Create a new WorkGraph item.

        On a finish-by ``ContractMismatchError``, use ``returned_item_id``
        with ``workgraph_get`` to inspect the possibly committed item instead
        of repeating create. The error preserves a valid returned revision too.
        """
        params: dict[str, Any] = {"title": title, **kwargs}
        raw = await self._runtime._rpc("meta/workgraph/create", params)
        item_data = raw.get("item", raw) if isinstance(raw, dict) else raw
        if "finish_by" in params:
            _verify_finish_by(params["finish_by"], item_data)
        return WorkGraphItem.from_dict(item_data)

    async def workgraph_update(
        self, id: str, expected_revision: int, **kwargs: Any
    ) -> WorkGraphItem:
        """Update a WorkGraph item's mutable fields (CAS via ``expected_revision``).

        ``finish_by`` omitted or None keeps it. Use
        ``{"op": "set", "value": "<RFC3339>"}`` to set the nonoperative
        target, or ``{"op": "clear"}`` to clear it. The helper checks only
        that the returned item carries a target after a set and none after a
        clear (it reads no timestamp), and raises ``ContractMismatchError`` if
        the gateway did not apply it. The mutation may already have committed;
        it is not retried.
        Read the error's ``returned_item_id`` with ``workgraph_get`` when present.
        Terminal items are refused by the gateway before this check.
        """
        params: dict[str, Any] = {
            "id": id,
            "expected_revision": expected_revision,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/update", params)
        item_data = raw.get("item", raw) if isinstance(raw, dict) else raw
        if "finish_by" in params:
            _verify_finish_by(params["finish_by"], item_data, update=True)
        return WorkGraphItem.from_dict(item_data)

    async def workgraph_claim(
        self,
        id: str,
        expected_revision: int,
        owner: dict[str, Any],
        **kwargs: Any,
    ) -> WorkGraphItem:
        """Claim a WorkGraph item for an owner (CAS via ``expected_revision``)."""
        params: dict[str, Any] = {
            "id": id,
            "expected_revision": expected_revision,
            "owner": owner,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/claim", params)
        return WorkGraphItem.written(raw)

    async def workgraph_release(
        self, id: str, expected_revision: int, **kwargs: Any
    ) -> WorkGraphItem:
        """Release a claimed WorkGraph item (CAS via ``expected_revision``)."""
        params: dict[str, Any] = {
            "id": id,
            "expected_revision": expected_revision,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/release", params)
        return WorkGraphItem.written(raw)

    async def workgraph_close(
        self, id: str, expected_revision: int, **kwargs: Any
    ) -> WorkGraphItem:
        """Close a WorkGraph item (default status ``completed``)."""
        params: dict[str, Any] = {
            "id": id,
            "expected_revision": expected_revision,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/close", params)
        return WorkGraphItem.written(raw)

    async def workgraph_block(
        self, id: str, expected_revision: int, **kwargs: Any
    ) -> WorkGraphItem:
        """Mark a WorkGraph item blocked (CAS via ``expected_revision``)."""
        params: dict[str, Any] = {
            "id": id,
            "expected_revision": expected_revision,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/block", params)
        return WorkGraphItem.written(raw)

    async def workgraph_unblock(
        self, id: str, expected_revision: int, *, namespace: str | None = None
    ) -> WorkGraphItem:
        """Reopen a blocked WorkGraph item at the expected revision."""
        params: dict[str, Any] = {"id": id, "expected_revision": expected_revision}
        if namespace is not None:
            params["namespace"] = namespace
        raw = await self._runtime._rpc("meta/workgraph/unblock", params)
        return WorkGraphItem.written(raw)

    async def workgraph_link(
        self, kind: str, from_id: str, to_id: str, **kwargs: Any
    ) -> WorkGraphEdge:
        """Link two WorkGraph items with an edge (e.g. ``blocks``, ``parent``)."""
        params: dict[str, Any] = {
            "kind": kind,
            "from_id": from_id,
            "to_id": to_id,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/link", params)
        edge_data = raw.get("edge", raw) if isinstance(raw, dict) else raw
        return WorkGraphEdge.from_dict(edge_data)

    async def workgraph_add_evidence(
        self,
        id: str,
        expected_revision: int,
        evidence: dict[str, Any],
        **kwargs: Any,
    ) -> WorkGraphItem:
        """Attach an evidence reference to a WorkGraph item."""
        params: dict[str, Any] = {
            "id": id,
            "expected_revision": expected_revision,
            "evidence": evidence,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/evidence/add", params)
        return WorkGraphItem.written(raw)

    async def workgraph_escalate_policy(
        self,
        binding_id: str,
        id: str,
        expected_revision: int,
        completion_policy: dict[str, Any],
        **kwargs: Any,
    ) -> WorkGraphItem:
        """Escalate a WorkGraph item's completion policy under a goal's authority.

        The witness (``AttentionContextProjection``) is fetched server-side
        from ``binding_id`` — the SDK does not build or forward it.
        """
        params: dict[str, Any] = {
            "binding_id": binding_id,
            "id": id,
            "expected_revision": expected_revision,
            "completion_policy": completion_policy,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/policy/escalate", params)
        return WorkGraphItem.written(raw)

    async def workgraph_goal_create(
        self, title: str, target: dict[str, Any], **kwargs: Any
    ) -> WorkGraphGoalResult:
        """Create a goal work item plus its attention binding.

        ``target`` is one of three forms, each naming something different.
        ``{"kind": "identity", "identity": name}`` takes an identity's name
        and names the member seated for it in the runtime's mob (the gateway
        stores that member's owner key; a name beginning with ``mk--`` is
        refused). ``{"kind": "session", "session_id": ...}`` takes a session
        id. ``{"kind": "owner", "owner_key": {"kind": ..., "id": ...}}``
        takes an owner key and stores it as written; a member's key is
        ``mob/<mob_id>/agent/<member_id>``. Read the stored target from the
        result's ``attention.target``. The refusal of a target that is a
        member private to a person names the member by its member id
        (``data.member``, the encoded form ``mk--...`` for a name that is
        not a valid member id as written), not by the name sent.
        On a finish-by ``ContractMismatchError``, read ``returned_item_id``
        with ``workgraph_get`` when present instead of repeating goal creation;
        the item and its attention binding may already have committed.
        """
        params: dict[str, Any] = {"title": title, "target": target, **kwargs}
        raw = await self._runtime._rpc("meta/workgraph/goal/create", params)
        if "finish_by" in params:
            item_data = raw.get("item") if isinstance(raw, dict) else None
            _verify_finish_by(params["finish_by"], item_data)
        return WorkGraphGoalResult.from_dict(raw)

    async def workgraph_goal_confirm(
        self, binding_id: str, expected_revision: int, **kwargs: Any
    ) -> WorkGraphGoalResult:
        """Confirm a goal's completion (CAS via ``expected_revision``)."""
        params: dict[str, Any] = {
            "binding_id": binding_id,
            "expected_revision": expected_revision,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/goal/confirm", params)
        return WorkGraphGoalResult.from_dict(raw)

    async def workgraph_goal_request_close(
        self, binding_id: str, expected_revision: int, **kwargs: Any
    ) -> WorkGraphGoalResult:
        """Request closure of a goal (default status ``completed``)."""
        params: dict[str, Any] = {
            "binding_id": binding_id,
            "expected_revision": expected_revision,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/goal/request_close", params)
        return WorkGraphGoalResult.from_dict(raw)

    async def workgraph_attention_pause(
        self, binding_id: str, expected_revision: int, **kwargs: Any
    ) -> WorkGraphAttentionBinding:
        """Pause an attention binding (optionally until a given time)."""
        params: dict[str, Any] = {
            "binding_id": binding_id,
            "expected_revision": expected_revision,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/attention/pause", params)
        binding_data = raw.get("attention", raw) if isinstance(raw, dict) else raw
        return WorkGraphAttentionBinding.from_dict(binding_data)

    async def workgraph_attention_resume(
        self, binding_id: str, expected_revision: int, **kwargs: Any
    ) -> WorkGraphAttentionBinding:
        """Resume a paused attention binding."""
        params: dict[str, Any] = {
            "binding_id": binding_id,
            "expected_revision": expected_revision,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/attention/resume", params)
        binding_data = raw.get("attention", raw) if isinstance(raw, dict) else raw
        return WorkGraphAttentionBinding.from_dict(binding_data)

    async def workgraph_attention_reassign(
        self,
        binding_id: str,
        expected_revision: int,
        target: dict[str, Any],
        **kwargs: Any,
    ) -> WorkGraphAttentionReassignResult:
        """Reassign an attention binding to a new target.

        The witness is fetched server-side from ``binding_id``, mirroring
        ``workgraph_escalate_policy``.
        """
        params: dict[str, Any] = {
            "binding_id": binding_id,
            "expected_revision": expected_revision,
            "target": target,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/workgraph/attention/reassign", params)
        return WorkGraphAttentionReassignResult.from_dict(raw)

    async def workgraph_attention_prune(
        self, updated_before: str | None = None, **kwargs: Any
    ) -> int:
        """Prune TERMINAL (superseded/stopped) attention binding rows.

        The workgraph event stream keeps the audit history; binding rows
        otherwise grow monotonically with reassignment churn.  Pass an
        RFC3339 ``updated_before`` to prune only rows last updated strictly
        before that instant.  Returns the number of rows pruned.
        """
        params: dict[str, Any] = dict(kwargs)
        if updated_before is not None:
            params["updated_before"] = updated_before
        raw = await self._runtime._rpc("meta/workgraph/attention/prune", params)
        pruned = raw.get("pruned", 0) if isinstance(raw, dict) else 0
        return int(pruned)

    # -----------------------------------------------------------------
    # Work orders: meta/workgraph/orders/* and meta/workgraph/exchanges/*
    # -----------------------------------------------------------------

    async def workgraph_orders_offer(
        self,
        operation_key: str,
        offer: WorkOrderOffer | Mapping[str, Any],
    ) -> WorkOrderOutcome:
        """Offer a work order as the host, exactly once under
        ``operation_key`` (``meta/workgraph/orders/offer``).

        ``offer`` is a :class:`~meerkat_meta.work_orders.WorkOrderOffer`
        (``WorkOrderOffer.transfer(...)``, ``WorkOrderOffer.assign(...)``)
        or Core's offer request as a mapping. Its acceptor is a member of
        this handle's mob by name, or Core's designation of another owner
        of this graph.

        ``operation_key`` is yours and required: the SDK never makes one.
        The same key and offer again answer ``replayed`` with the first
        receipt and write nothing, so a retry after a lost answer passes
        the key of the first attempt; the same key with another offer
        answers ``conflict``. A refused offer writes nothing and records no
        key: the same key is a new attempt later.

        Raises :class:`~meerkat_meta.errors.WorkOrderRefusedError` for a
        refusal. Every failure on the acceptor's side is the one refusal
        ``authority_not_live``.
        """
        params = work_order_offer_params(offer)
        params["operation_key"] = _work_order_operation_key(operation_key)
        raw = await self._runtime._rpc("meta/workgraph/orders/offer", params)
        return WorkOrderOutcome.from_dict(raw)

    async def _workgraph_order_input(
        self,
        method: str,
        operation_key: str,
        order_id: str,
        expected_version: int,
        members: dict[str, Any],
    ) -> WorkOrderOutcome:
        """One keyed input on an order that exists. The method names the
        input's kind; ``members`` are the input's own, beside the key, the
        order and the version that was read."""
        key = _work_order_operation_key(operation_key)
        if not isinstance(order_id, str):
            raise TypeError("order_id must be a string")
        if isinstance(expected_version, bool) or not isinstance(expected_version, int):
            raise TypeError("expected_version must be an integer")
        if expected_version < 0:
            raise ValueError("expected_version must not be negative")
        params: dict[str, Any] = {
            "operation_key": key,
            "order_id": order_id,
            "expected_version": expected_version,
            **members,
        }
        raw = await self._runtime._rpc(method, params)
        return WorkOrderOutcome.from_dict(raw)

    async def workgraph_orders_withdraw(
        self,
        operation_key: str,
        order_id: str,
        expected_version: int,
        *,
        reason: str | Mapping[str, Any] | None = None,
        extra: Mapping[str, Any] | None = None,
    ) -> WorkOrderOutcome:
        """Withdraw an order the host offered, exactly once under
        ``operation_key`` (``meta/workgraph/orders/withdraw``).

        ``expected_version`` is the order's ``version`` as it was read: an
        order that moved since refuses ``stale_order_version``, whose
        details carry ``current``. ``reason`` says why, if stated: a note,
        or a reason object
        (:func:`~meerkat_meta.work_orders.work_order_reason`).
        ``operation_key`` is yours and required, as for
        :meth:`workgraph_orders_offer`. Only the order's offerer withdraws
        it: its acceptor is refused ``not_offerer``, and a caller that is
        no party of the order ``order_not_found``.
        """
        return await self._workgraph_order_input(
            "meta/workgraph/orders/withdraw",
            operation_key,
            order_id,
            expected_version,
            work_order_input_params(reason=reason, extra=extra),
        )

    async def workgraph_orders_accept(
        self,
        operation_key: str,
        order_id: str,
        expected_version: int,
        *,
        extra: Mapping[str, Any] | None = None,
    ) -> WorkOrderOutcome:
        """Accept an order offered to the host, exactly once under
        ``operation_key`` (``meta/workgraph/orders/accept``).

        The caller must be the order's intended acceptor: find such orders
        with ``workgraph_orders_pending("acceptor")``. The order's offerer
        is refused ``not_intended_acceptor``, and a caller that is no
        party of the order ``order_not_found``. The acceptance of a
        transfer moves the whole item to the acceptor; of an assign it
        creates the proposed item with the acceptor's claim. An offer that
        has run out refuses ``offer_expired``, and an item that moved past
        the offered revision ``item_revision_moved``.

        This call accepts for the host as a principal. A mob member accepts
        its own orders through its tools, bound to its seat: no call speaks
        for a member.
        """
        return await self._workgraph_order_input(
            "meta/workgraph/orders/accept",
            operation_key,
            order_id,
            expected_version,
            work_order_input_params(extra=extra),
        )

    async def workgraph_orders_decline(
        self,
        operation_key: str,
        order_id: str,
        expected_version: int,
        reason: str | Mapping[str, Any],
        *,
        extra: Mapping[str, Any] | None = None,
    ) -> WorkOrderOutcome:
        """Decline an order offered to the host, exactly once under
        ``operation_key`` (``meta/workgraph/orders/decline``).

        ``reason`` says why: a note for the offerer, or a reason object
        (:func:`~meerkat_meta.work_orders.work_order_reason`; an empty one
        states nothing). The caller must be the order's intended acceptor,
        as for :meth:`workgraph_orders_accept`.
        """
        if reason is None:
            raise TypeError("reason is required: a note or a reason object")
        return await self._workgraph_order_input(
            "meta/workgraph/orders/decline",
            operation_key,
            order_id,
            expected_version,
            work_order_input_params(reason=reason, extra=extra),
        )

    async def workgraph_orders_close(
        self,
        operation_key: str,
        order_id: str,
        expected_version: int,
        outcome: str,
        *,
        evidence: Sequence[str | Mapping[str, Any]] | None = None,
        reason: str | Mapping[str, Any] | None = None,
        result: str | None = None,
        file_result: WorkOrderFileResult | None = None,
        extra: Mapping[str, Any] | None = None,
    ) -> WorkOrderOutcome:
        """Close an accepted order the host holds, exactly once under
        ``operation_key`` (``meta/workgraph/orders/close``).

        ``outcome`` is ``completed``, ``failed`` or ``cancelled``
        (``handed_over`` cannot be requested: a successor order's
        acceptance records it). ``completed`` needs ``evidence``
        (``evidence_required`` otherwise): each entry is the id of evidence
        already recorded on the subject item, or an evidence object; an id
        the item does not hold refuses ``evidence_unknown``. ``reason``
        says why, for an unsuccessful closure. ``result`` is a text for
        the other party, read as the closure's ``result``: Core takes it
        only with the outcome ``completed``, and answers invalid input
        otherwise; it is sent only when given, and one that is empty is
        refused here. A completed order may link a published revision
        via file_result. Include its evidence id in evidence. The caller
        must be the holder of the accepted order.
        """
        if not isinstance(outcome, str):
            raise TypeError("outcome must be a string")
        return await self._workgraph_order_input(
            "meta/workgraph/orders/close",
            operation_key,
            order_id,
            expected_version,
            work_order_input_params(
                outcome=outcome, evidence=evidence, reason=reason, result=result,
                file_result=file_result, extra=extra
            ),
        )

    async def workgraph_orders_sever(
        self,
        operation_key: str,
        order_id: str,
        expected_version: int,
        *,
        reason: str | Mapping[str, Any] | None = None,
        extra: Mapping[str, Any] | None = None,
    ) -> WorkOrderOutcome:
        """End an accepted order whose holder is gone, exactly once under
        ``operation_key`` (``meta/workgraph/orders/sever``).

        It ends nothing a live holder holds: while the holder sits in the
        seat the order pinned and holds the item, the sever refuses
        ``order_state_mismatch`` and writes nothing. It commits once the
        host knows that seat has ended (the member was reset, respawned or
        retired) or the holder's claim on the item is gone. What the commit
        records follows from what it finds, never from the request: the
        receipt's ``input`` is ``sever`` or ``lapse``, and the order's
        state ``severed`` or ``lapsed``.

        The order's offerer may ask it, and so may an operator of the host:
        the host's own connection, which this call uses, is one (read the
        order's version with :meth:`workgraph_orders_get` first). Without
        that standing a caller that is no party of the order is answered
        ``order_not_found``, as for an order that does not exist.
        """
        return await self._workgraph_order_input(
            "meta/workgraph/orders/sever",
            operation_key,
            order_id,
            expected_version,
            work_order_input_params(reason=reason, extra=extra),
        )

    async def workgraph_orders_get(
        self, order_id: str, *, exchange: str | None = None
    ) -> WorkOrderRead:
        """Read one order by its id (``meta/workgraph/orders/get``).

        An order the caller is no party of answers exactly like one that
        does not exist (the refusal ``order_not_found``), except for an
        operator of the host, which reads any one order of the mob by its
        id. The host's own connection, which this call uses, is one: that
        is how the host reads the version a sever states for an order it
        is no party of. The exception is this call's alone:
        :meth:`workgraph_orders_list` and :meth:`workgraph_orders_pending`
        list only the orders the caller is a party of. The key and digest
        of an input are in the read's decisions only where the reader made
        the input.

        ``exchange`` names a pair the caller follows (see
        :meth:`workgraph_orders_pairs`), at the handle of the pair's
        offering mob: the read is then of an order that mob sent under
        the pair, reduced to what the other side of the pair is told, and
        it says ``not_yet_carried`` where the host has not carried the
        offer yet. It is sent only when given. A pair the caller does not
        follow here is answered exactly as a pair that does not exist.
        """
        if not isinstance(order_id, str):
            raise TypeError("order_id must be a string")
        params: dict[str, Any] = {"order_id": order_id}
        if exchange is not None:
            if not isinstance(exchange, str):
                raise TypeError("exchange must be a string: a pair's id")
            params["exchange"] = exchange
        raw = await self._runtime._rpc("meta/workgraph/orders/get", params)
        return WorkOrderRead.from_dict(raw)

    async def workgraph_orders_list(
        self,
        *,
        namespace: str | None = None,
        mine: str | None = None,
        acceptor: Mapping[str, Any] | None = None,
        offerer: Mapping[str, Any] | None = None,
        item_id: str | None = None,
        parent_item_id: str | None = None,
        exchange: str | None = None,
        counterpart_order: str | None = None,
        states: Sequence[str] | None = None,
        limit: int | None = None,
        cursor: str | None = None,
        extra: Mapping[str, Any] | None = None,
    ) -> WorkOrderPage:
        """List the host's orders through Core's filter
        (``meta/workgraph/orders/list``).

        ``mine`` selects the orders in which the caller itself plays that
        part (``offerer``, ``acceptor``, ``holder``); ``acceptor`` and
        ``offerer`` select by designation; ``states`` by stored state
        (every state when absent). ``cursor`` continues after an earlier
        page's ``next_cursor``. ``extra`` holds any further member of
        Core's filter. The realm is the runtime's own: a filter that names
        ``realm_id`` raises ``ValueError`` and sends nothing.

        ``exchange`` names a pair. At the handle of the pair's offering
        mob, a list that names a pair the caller follows (see
        :meth:`workgraph_orders_pairs`) and selects by nothing else lists
        the orders that mob sent under the pair, each reduced to what the
        other side of the pair is told; the page's ``not_yet_carried``
        then names those among them the host has not carried yet. A
        filter that selects by anything else beside the pair is served as
        the caller's own list.
        """
        params = work_order_filter_params(
            namespace=namespace,
            mine=mine,
            acceptor=acceptor,
            offerer=offerer,
            item_id=item_id,
            parent_item_id=parent_item_id,
            exchange=exchange,
            counterpart_order=counterpart_order,
            states=states,
            limit=limit,
            cursor=cursor,
            extra=extra,
        )
        raw = await self._runtime._rpc("meta/workgraph/orders/list", params)
        return WorkOrderPage.from_dict(raw)

    async def workgraph_orders_pending(
        self,
        role: str | None = None,
        *,
        namespace: str | None = None,
        acceptor: Mapping[str, Any] | None = None,
        offerer: Mapping[str, Any] | None = None,
        item_id: str | None = None,
        parent_item_id: str | None = None,
        exchange: str | None = None,
        counterpart_order: str | None = None,
        limit: int | None = None,
        cursor: str | None = None,
        extra: Mapping[str, Any] | None = None,
    ) -> WorkOrderPage:
        """List the host's orders that are still offered
        (``meta/workgraph/orders/pending``).

        ``role`` is the part the caller plays in them: ``offerer`` (offered
        by it) or ``acceptor`` (offered to it: the orders it may accept or
        decline). It is sent only when given; the gateway reads
        ``offerer`` otherwise. The other arguments narrow the read as for
        :meth:`workgraph_orders_list`; the gateway sets the part and the
        state itself. An order listed here can have run out: read each
        order's ``standing``.
        """
        params = work_order_filter_params(
            namespace=namespace,
            acceptor=acceptor,
            offerer=offerer,
            item_id=item_id,
            parent_item_id=parent_item_id,
            exchange=exchange,
            counterpart_order=counterpart_order,
            limit=limit,
            cursor=cursor,
            extra=extra,
        )
        if role is not None:
            if not isinstance(role, str):
                raise TypeError("role must be a string")
            params["role"] = role
        raw = await self._runtime._rpc("meta/workgraph/orders/pending", params)
        return WorkOrderPage.from_dict(raw)

    async def workgraph_orders_pairs(self) -> tuple[WorkOrderFollowedPair, ...]:
        """List the pairs of the host's exchange in force that name this
        handle's mob and that the caller follows
        (``meta/workgraph/orders/pairs``).

        A caller follows a pair where it may view both of its mobs; the
        host's own connection, which this call uses, follows every pair.
        Each pair comes with its id, the host's label for it, its two
        mobs and the side this mob is on. The id is what
        :meth:`workgraph_orders_list` and :meth:`workgraph_orders_get`
        take as ``exchange``, at the handle of the pair's offering mob.
        A caller that follows none reads an empty tuple, as on a host
        that declared no pair. The call sends no params and writes
        nothing.
        """
        raw = await self._runtime._rpc("meta/workgraph/orders/pairs", {})
        return work_order_followed_pairs(raw)

    async def workgraph_exchanges_get(self) -> WorkOrderExchange:
        """Read the host's applied exchange declaration
        (``meta/workgraph/exchanges/get``): its rows, and for each member a
        row names as its acceptor whether an apply made in this load of its
        mob pinned its seat, and why not otherwise.

        The exchange is the host's own, one for all its mobs: every handle
        reads the same one.
        """
        raw = await self._runtime._rpc("meta/workgraph/exchanges/get", {})
        return WorkOrderExchange.from_dict(raw)

    async def workgraph_exchanges_apply(
        self,
        declaration: str,
        *,
        revision: int | None = None,
    ) -> WorkOrderExchange:
        """Apply an exchange declaration and pin, for this load of its mob,
        the seat each member a row names has now, as its acceptor or as
        one that may offer under it (``meta/workgraph/exchanges/apply``).

        ``declaration`` is the declaration as TOML text. ``revision``, when
        given, must be the declaration's own revision: a guard against
        applying another text than the one meant. The answer is the applied
        declaration with ``outcome`` ``applied``, or ``unchanged`` for the
        declaration that was applied already; either way its members are
        pinned again, which is how a member seated after an apply, or a
        mob loaded again, is reached.

        Host call only: the gateway serves it on the host's connection and
        on no other surface. Raises
        :class:`~meerkat_meta.errors.WorkOrderExchangeError`: an older
        revision or other content under the applied revision is
        :class:`~meerkat_meta.errors.WorkOrderExchangeApplyRefusedError`,
        and nothing changed.
        """
        if not isinstance(declaration, str):
            raise TypeError("declaration must be the exchange declaration as TOML text")
        params: dict[str, Any] = {"declaration": declaration}
        if revision is not None:
            if isinstance(revision, bool) or not isinstance(revision, int):
                raise TypeError("revision must be an integer")
            params["revision"] = revision
        raw = await self._runtime._rpc("meta/workgraph/exchanges/apply", params)
        return WorkOrderExchange.from_dict(raw)

    # -----------------------------------------------------------------
    # Mob announcements: meta/mob_announcements/*
    # -----------------------------------------------------------------

    async def _announcement_rpc(
        self,
        method: str,
        params: dict[str, Any],
        optional: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        """Call one mob announcement method.

        ``optional`` params are sent only when set: the gateway's params are
        strict, and an absent one takes the gateway's default. Method-not-found
        on a method that came with sources surfaces as "Meta does not support
        sources".
        """
        sent = dict(params)
        sent.update({key: value for key, value in (optional or {}).items() if value is not None})
        try:
            raw = await self._runtime._rpc(f"meta/mob_announcements/{method}", sent)
        except RpcError as err:
            full = f"meta/mob_announcements/{method}"
            if err.code != _JSONRPC_METHOD_NOT_FOUND or full in _ANNOUNCEMENT_METHODS_BEFORE_SOURCES:
                raise
            raise RpcError(
                code=err.code,
                message=f"Meta does not support sources: the gateway has no {full}",
                request_id=err.request_id,
                method=err.method or full,
                data=err.data,
            ) from err
        return raw if isinstance(raw, dict) else {}

    async def announce(
        self,
        source_key: str,
        topics: list[str] | tuple[str, ...],
        body: str,
        *,
        mob_id: str | None = None,
        correlation_id: str | None = None,
        causes: list[dict[str, str]] | None = None,
    ) -> AnnounceResult:
        """Announce as the host into a mob hosted here (this gateway's own by
        default).

        ``source_key`` is the announcement's stable identity in its mob: the
        same key with the same content replays (``replayed``), with other
        content it is refused (:class:`AnnouncementConflictError`).
        ``causes`` names earlier announcements (``{"mob_id", "source_key"}``).
        """
        raw = await self._announcement_rpc(
            "announce",
            {"source_key": source_key, "topics": list(topics), "body": body},
            {"mob_id": mob_id, "correlation_id": correlation_id, "causes": causes},
        )
        return AnnounceResult.from_dict(raw)

    async def announcement_get(self, mob_id: str, source_key: str) -> Announcement | None:
        """One announcement by its mob and source key, or ``None``."""
        raw = await self._announcement_rpc("get", {"mob_id": mob_id, "source_key": source_key})
        announcement = raw.get("announcement")
        return Announcement.from_dict(announcement) if isinstance(announcement, dict) else None

    async def announcement_subscription_put(
        self,
        operation_id: str,
        subscription_id: str,
        member: AnnouncementMember | dict[str, str],
        topics: list[str] | tuple[str, ...],
        *,
        mobs: list[str] | tuple[str, ...] | None = None,
        start: Any | None = None,
        expected_revision: int | None = None,
        delivery: dict[str, Any] | None = None,
    ) -> AnnouncementSubscription:
        """Create a subscription, or replace its selector at
        ``expected_revision``.

        ``mobs`` are the mobs hosted here whose announcements it takes (this
        gateway's own when absent); ``start`` is its start frontier (now by
        default). ``delivery`` is ``{"await_handling": bool}``: whether the
        member's next batch waits until the turn of its previous one has
        ended, for at most 15 minutes. Left out, the gateway decides: on for
        the triage member of a triage route that takes a selected topic, off
        otherwise. ``operation_id`` makes a retry safe: the same operation
        replays its answer.
        """
        raw = await self._announcement_rpc(
            "subscriptions/put",
            {
                "operation_id": operation_id,
                "subscription_id": subscription_id,
                "member": _announcement_member(member),
                "topics": list(topics),
            },
            {
                "mobs": list(mobs) if mobs is not None else None,
                "start": start,
                "expected_revision": expected_revision,
                "delivery": dict(delivery) if delivery is not None else None,
            },
        )
        return AnnouncementSubscription.from_dict(raw.get("subscription"))

    async def announcement_role_template_put(
        self,
        operation_id: str,
        template_id: str,
        members: AnnouncementRoleSelector | dict[str, str],
        topics: list[str] | tuple[str, ...],
        *,
        mobs: list[str] | tuple[str, ...] | None = None,
        expected_revision: int | None = None,
        delivery: dict[str, Any] | None = None,
    ) -> AnnouncementRoleTemplate:
        """Create a role template, or replace its selector at
        ``expected_revision``: ``subscriptions/put`` with ``members``
        (``{"mob_id", "role"}``) instead of one member.

        Each member of the mob with the role captures through a child
        subscription, made at the first announcement it matches. A template
        starts now. Its id is at most 200 bytes, and a subscription and a
        role template never share an id (``subscription_id_taken``). The
        subscription verbs and ``announcement_subscription_get`` take its id.
        ``delivery`` (``{"await_handling": bool}``) is every child's, as for
        ``announcement_subscription_put``; it is sent only when set.
        """
        selector = members.to_dict() if isinstance(members, AnnouncementRoleSelector) else dict(members)
        raw = await self._announcement_rpc(
            "subscriptions/put",
            {
                "operation_id": operation_id,
                "subscription_id": template_id,
                "members": selector,
                "topics": list(topics),
            },
            {
                "mobs": list(mobs) if mobs is not None else None,
                "expected_revision": expected_revision,
                "delivery": dict(delivery) if delivery is not None else None,
            },
        )
        return AnnouncementRoleTemplate.from_dict(raw.get("subscription"))

    async def _announcement_subscription_change(
        self, change: str, operation_id: str, subscription_id: str, expected_revision: int
    ) -> AnnouncementSubscriptionChange:
        raw = await self._announcement_rpc(
            f"subscriptions/{change}",
            {
                "operation_id": operation_id,
                "subscription_id": subscription_id,
                "expected_revision": expected_revision,
            },
        )
        return AnnouncementSubscriptionChange.from_dict(raw)

    async def announcement_subscription_pause(
        self, operation_id: str, subscription_id: str, expected_revision: int
    ) -> AnnouncementSubscriptionChange:
        """Pause a subscription: it keeps capturing and delivers nothing new
        until resumed."""
        return await self._announcement_subscription_change(
            "pause", operation_id, subscription_id, expected_revision
        )

    async def announcement_subscription_resume(
        self, operation_id: str, subscription_id: str, expected_revision: int
    ) -> AnnouncementSubscriptionChange:
        """Resume a paused subscription."""
        return await self._announcement_subscription_change(
            "resume", operation_id, subscription_id, expected_revision
        )

    async def announcement_subscription_cancel(
        self, operation_id: str, subscription_id: str, expected_revision: int
    ) -> AnnouncementSubscriptionChange:
        """Cancel a subscription; terminal. Sealed batches settle from their
        own native evidence (``unresolved_batches``)."""
        return await self._announcement_subscription_change(
            "cancel", operation_id, subscription_id, expected_revision
        )

    async def announcement_subscription_get(self, subscription_id: str) -> AnnouncementSubscriptionView:
        """A subscription (``None`` when unknown) and why its member's
        deliveries wait, if they do."""
        raw = await self._announcement_rpc("subscriptions/get", {"subscription_id": subscription_id})
        return AnnouncementSubscriptionView.from_dict(raw)

    async def announcement_subscription_list(
        self,
        *,
        member: AnnouncementMember | dict[str, str] | None = None,
        after: str | None = None,
        limit: int | None = None,
    ) -> list[AnnouncementSubscription]:
        """A page of subscriptions, optionally one member's, after a
        subscription id."""
        raw = await self._announcement_rpc(
            "subscriptions/list",
            {},
            {
                "member": _announcement_member(member) if member is not None else None,
                "after": after,
                "limit": limit,
            },
        )
        rows = raw.get("subscriptions")
        return [AnnouncementSubscription.from_dict(row) for row in rows] if isinstance(rows, list) else []

    async def announcement_delivery_list(
        self,
        *,
        member: AnnouncementMember | dict[str, str] | None = None,
        subscription_id: str | None = None,
        after: str | None = None,
        limit: int | None = None,
    ) -> list[AnnouncementBatch]:
        """A page of delivery batches, by member or subscription."""
        raw = await self._announcement_rpc(
            "deliveries/list",
            {},
            {
                "member": _announcement_member(member) if member is not None else None,
                "subscription_id": subscription_id,
                "after": after,
                "limit": limit,
            },
        )
        rows = raw.get("deliveries")
        return [AnnouncementBatch.from_dict(row) for row in rows] if isinstance(rows, list) else []

    async def announcement_delivery_observe(self, batch_id: str) -> AnnouncementDeliveryObservation:
        """Read a batch and its native delivery status live, without
        changing anything."""
        raw = await self._announcement_rpc("deliveries/observe", {"batch_id": batch_id})
        return AnnouncementDeliveryObservation.from_dict(raw)

    async def announcement_delivery_reconcile(self, batch_id: str) -> AnnouncementDeliveryObservation:
        """Read a batch's native delivery status and settle the batch from
        that evidence."""
        raw = await self._announcement_rpc("deliveries/reconcile", {"batch_id": batch_id})
        return AnnouncementDeliveryObservation.from_dict(raw)

    async def announcement_delivery_redeliver(self, operation_id: str, batch_id: str) -> AnnouncementBatchHandling:
        """Owe a batch's held items again, for the member's next batch, after
        a fresh coverage check; only a batch whose handling is ``unhandled``
        with held items (``not_held`` otherwise)."""
        raw = await self._announcement_rpc(
            "deliveries/redeliver", {"operation_id": operation_id, "batch_id": batch_id}
        )
        return AnnouncementBatchHandling.from_dict(raw.get("handling"))

    async def announcement_delivery_dismiss(self, operation_id: str, batch_id: str) -> AnnouncementBatchHandling:
        """Settle a batch's held items as handled by an operator; only a batch
        whose handling is ``unhandled`` with held items (``not_held``
        otherwise)."""
        raw = await self._announcement_rpc(
            "deliveries/dismiss", {"operation_id": operation_id, "batch_id": batch_id}
        )
        return AnnouncementBatchHandling.from_dict(raw.get("handling"))

    async def announcement_source_put(
        self,
        operation_id: str,
        source_id: str,
        identity: dict[str, Any],
        observation: dict[str, Any],
        topics: list[str] | tuple[str, ...],
        audience: list[dict[str, Any]],
        *,
        mob_id: str | None = None,
        expected_revision: int | None = None,
        new_generation: bool | None = None,
        connection: dict[str, Any] | None = None,
        routes: list[dict[str, Any]] | None = None,
        conversation_members: list[dict[str, str]] | None = None,
        start: dict[str, Any] | None = None,
        delivery: dict[str, Any] | None = None,
        health_policy: dict[str, Any] | None = None,
        runner: dict[str, Any] | None = None,
    ) -> AnnouncementSourcePutResult:
        """Declare a source, replace its declaration at
        ``expected_revision``, or start its next generation
        (``new_generation``).

        ``identity`` is ``{"provider", "principal", "scope"}``;
        ``observation`` is ``{"baseline", "deletions"}``; ``audience`` lists
        who may receive its items. ``routes`` defaults to one direct route.
        ``runner`` (``{"host_runnable", "every_seconds"}``) names the host
        runnable a schedule service runs to collect it.
        """
        raw = await self._announcement_rpc(
            "sources/put",
            {
                "operation_id": operation_id,
                "source_id": source_id,
                "identity": identity,
                "observation": observation,
                "topics": list(topics),
                "audience": list(audience),
            },
            {
                "mob_id": mob_id,
                "expected_revision": expected_revision,
                "new_generation": new_generation,
                "connection": connection,
                "routes": routes,
                "conversation_members": conversation_members,
                "start": start,
                "delivery": delivery,
                "health_policy": health_policy,
                "runner": runner,
            },
        )
        return AnnouncementSourcePutResult.from_dict(raw)

    async def _announcement_source_change(
        self,
        change: str,
        operation_id: str,
        source_id: str,
        expected_revision: int,
        optional: dict[str, Any],
    ) -> AnnouncementSource:
        raw = await self._announcement_rpc(
            f"sources/{change}",
            {"operation_id": operation_id, "source_id": source_id, "expected_revision": expected_revision},
            optional,
        )
        return AnnouncementSource.from_dict(raw.get("source"))

    async def announcement_source_pause(
        self, operation_id: str, source_id: str, expected_revision: int, *, mob_id: str | None = None
    ) -> AnnouncementSource:
        """Pause a source: it takes no collector step until resumed and keeps
        its cursor."""
        return await self._announcement_source_change(
            "pause", operation_id, source_id, expected_revision, {"mob_id": mob_id}
        )

    async def announcement_source_resume(
        self,
        operation_id: str,
        source_id: str,
        expected_revision: int,
        *,
        mob_id: str | None = None,
        rebaseline: bool | None = None,
    ) -> AnnouncementSource:
        """Resume a paused source from its kept cursor, or from a fresh
        baseline with ``rebaseline=True``."""
        return await self._announcement_source_change(
            "resume", operation_id, source_id, expected_revision, {"mob_id": mob_id, "rebaseline": rebaseline}
        )

    async def announcement_source_end(
        self, operation_id: str, source_id: str, expected_revision: int, *, mob_id: str | None = None
    ) -> AnnouncementSource:
        """End a source's generation. A later declaration starts the next
        one."""
        return await self._announcement_source_change(
            "end", operation_id, source_id, expected_revision, {"mob_id": mob_id}
        )

    async def announcement_source_get(
        self, source_id: str, *, mob_id: str | None = None, include_streams: bool | None = None
    ) -> AnnouncementSourceView:
        """One source (``None`` when the mob has none by that id), with its
        cursor token and failure detail, and its streams when
        ``include_streams`` is set."""
        raw = await self._announcement_rpc(
            "sources/get", {"source_id": source_id}, {"mob_id": mob_id, "include_streams": include_streams}
        )
        return AnnouncementSourceView.from_dict(raw)

    async def announcement_source_list(
        self,
        *,
        mob_id: str | None = None,
        after: str | None = None,
        state: str | None = None,
        limit: int | None = None,
        escalated: bool | None = None,
    ) -> list[AnnouncementSource]:
        """A page of a mob's sources, or with ``escalated=True`` only those
        with an open escalation. A list shows each principal as its kind and
        digest only, and neither cursor tokens nor failure details."""
        raw = await self._announcement_rpc(
            "sources/list",
            {},
            {"mob_id": mob_id, "after": after, "state": state, "limit": limit, "escalated": escalated},
        )
        rows = raw.get("sources")
        return [AnnouncementSource.from_dict(row) for row in rows] if isinstance(rows, list) else []

    async def announcement_source_advance(
        self,
        operation_id: str,
        source_id: str,
        expected_revision: int,
        expected_version: int,
        principal: dict[str, Any],
        next_cursor: str | None,
        *,
        mob_id: str | None = None,
        page: dict[str, Any] | None = None,
        coverage: str | dict[str, Any] | None = None,
        items: list[dict[str, Any]] | None = None,
        streams: list[dict[str, Any]] | None = None,
        rebaseline: dict[str, Any] | None = None,
        observed: dict[str, Any] | None = None,
        collected_at_ms: int | None = None,
    ) -> SourceAdvanceResult:
        """One collector step: the items observed since the cursor, committed
        with the next cursor at ``expected_revision`` and
        ``expected_version``, under ``principal``.

        The final page of a baseline, a backfill or a stream onboarding says what
        it covered: ``coverage="complete"`` or ``{"gap": {"reason": ...}}``. A
        step that lost a race raises :class:`SourceVersionConflictError` or
        :class:`SourceStaleRevisionError` with the source's current position.
        """
        raw = await self._announcement_rpc(
            "sources/advance",
            {
                "operation_id": operation_id,
                "source_id": source_id,
                "expected_revision": expected_revision,
                "expected_version": expected_version,
                "principal": principal,
                "next_cursor": next_cursor,
            },
            {
                "mob_id": mob_id,
                "page": page,
                "coverage": coverage,
                "items": items,
                "streams": streams,
                "rebaseline": rebaseline,
                "observed": observed,
                "collected_at_ms": collected_at_ms,
            },
        )
        return SourceAdvanceResult.from_dict(raw)

    async def announcement_source_record_failure(
        self,
        operation_id: str,
        source_id: str,
        expected_revision: int,
        expected_version: int,
        principal: dict[str, Any],
        failure: dict[str, Any],
        *,
        mob_id: str | None = None,
    ) -> AnnouncementSource:
        """Record a collector failure (``{"class", "retry_after_ms"?,
        "detail"?}``), fenced like a step."""
        raw = await self._announcement_rpc(
            "sources/record_failure",
            {
                "operation_id": operation_id,
                "source_id": source_id,
                "expected_revision": expected_revision,
                "expected_version": expected_version,
                "principal": principal,
                "failure": failure,
            },
            {"mob_id": mob_id},
        )
        return AnnouncementSource.from_dict(raw.get("source"))

    async def announcement_member_get(
        self, member: AnnouncementMember | dict[str, str]
    ) -> AnnouncementMemberView:
        """A member's backlog, why its deliveries wait, and its open
        escalations."""
        raw = await self._announcement_rpc("members/get", {"member": _announcement_member(member)})
        return AnnouncementMemberView.from_dict(raw)

    async def announcement_member_list(
        self,
        *,
        after: AnnouncementMember | dict[str, str] | None = None,
        limit: int | None = None,
        escalated: bool | None = None,
    ) -> list[AnnouncementMemberView]:
        """A page of the members with an active or paused subscription, a
        suspend marker or an open escalation, in member order after
        ``after``, or with ``escalated=True`` only those with an open
        escalation."""
        raw = await self._announcement_rpc(
            "members/list",
            {},
            {
                "after": _announcement_member(after) if after is not None else None,
                "limit": limit,
                "escalated": escalated,
            },
        )
        rows = raw.get("members")
        return [AnnouncementMemberView.from_dict(row) for row in rows] if isinstance(rows, list) else []

    async def announcement_escalations_list(
        self,
        *,
        after: int | None = None,
        limit: int | None = None,
        open: bool | None = None,
    ) -> AnnouncementEscalationsPage:
        """The escalation events after the event cursor ``after`` (from the
        first one kept by default), or with ``open=True`` the open
        escalations. After a reconnect, read on from the last cursor a
        ``meta/on_error`` escalation event or this page's ``next`` named."""
        raw = await self._announcement_rpc(
            "escalations/list", {}, {"after": after, "limit": limit, "open": open}
        )
        return AnnouncementEscalationsPage.from_dict(raw)

    async def announcement_declarations_apply(
        self,
        declarations: dict[str, Any] | None = None,
        *,
        revision: int | None = None,
    ) -> AnnouncementDeclarationsView:
        """Apply declared sources and subscriptions now, and answer what is
        applied.

        ``declarations`` is ``{"revision", "sources"?, "subscriptions"?}`` in
        wire form, for a gateway that declares none or declares them inline;
        ``revision`` defaults to its own. Called with neither, a gateway whose
        declarations come from a sidecar file reads the file again. Any other
        combination is ``-32602``. A lower revision than the applied one
        raises ``AnnouncementRefusedError`` with ``declaration_rollback``, and
        the applied revision with other declarations
        ``declaration_digest_conflict``.
        """
        params: dict[str, Any] = {}
        if declarations is not None:
            params["declarations"] = dict(declarations)
            params["revision"] = revision if revision is not None else declarations.get("revision")
        elif revision is not None:
            params["revision"] = revision
        raw = await self._announcement_rpc("declarations/apply", params)
        return AnnouncementDeclarationsView.from_dict(raw)

    async def announcement_declarations_get(self) -> AnnouncementDeclarationsView:
        """The applied declarations' revision (0 before any) and digest, and
        where each record they manage stands."""
        raw = await self._announcement_rpc("declarations/get", {})
        return AnnouncementDeclarationsView.from_dict(raw)

    async def announcement_audit_list(
        self,
        *,
        mob_id: str | None = None,
        source_id: str | None = None,
        member: AnnouncementMember | dict[str, str] | None = None,
        action: str | None = None,
        after: int | None = None,
        limit: int | None = None,
    ) -> list[AnnouncementAuditEntry]:
        """A page of a mob's counted source audit entries, by source, member,
        action, or any of them."""
        raw = await self._announcement_rpc(
            "audit/list",
            {},
            {
                "mob_id": mob_id,
                "source_id": source_id,
                "member": _announcement_member(member) if member is not None else None,
                "action": action,
                "after": after,
                "limit": limit,
            },
        )
        rows = raw.get("entries")
        return [AnnouncementAuditEntry.from_dict(row) for row in rows] if isinstance(rows, list) else []

    # -----------------------------------------------------------------
    # Live (realtime) sessions — meta/live/* (mobkit 0.7.31)
    # -----------------------------------------------------------------

    async def live_open(
        self, identity: str, **kwargs: Any
    ) -> dict[str, Any]:
        """Open a realtime (live) channel on a member's session.

        Returns the transport bootstrap::

            {"channel_id": ..., "transport": {"type": "websocket",
             "url": ..., "token": ...}, "capabilities": {...},
             "continuity": {...}}

        The token is single-use with a short TTL — hand the URL to the
        client (device, satellite process) immediately.  Optional kwargs are
        forwarded (e.g. ``model=`` to override the realtime model,
        ``turning_mode=``).
        """
        params: dict[str, Any] = {"identity": identity, **kwargs}
        raw = await self._runtime._rpc("meta/live/open", params)
        return raw if isinstance(raw, dict) else {}

    async def live_open_typed(
        self,
        identity: str,
        execution_identity: LiveExecutionIdentityV1 | None = None,
        **kwargs: Any,
    ) -> LiveChannelHandle | PendingLiveChannelHandle:
        """Open a live channel and return the strict typed channel handle.

        ``execution_identity`` is serialized through the versioned v1
        envelope. This route requires WebRTC and sets ``transport="webrtc"``
        when omitted. Ordinary opens keep the gateway transport default.
        Legacy gateways remain readable for ordinary live opens by
        projecting the already-authorized caller target into an absent
        ``target_identity`` response field.
        """
        params: dict[str, Any] = {"identity": identity, **kwargs}
        advertised_feature_capabilities: list[str] | None = None
        if execution_identity is not None:
            if params.setdefault("transport", "webrtc") != "webrtc":
                raise ValueError("experimental live/open requires transport='webrtc'")
            forbidden = {
                "mode",
                "execution_mode",
                "profile",
                "profile_id",
                "execution_profile",
                "execution_profile_id",
                "delegation",
                "delegation_type",
                "delegation_model",
                "responses",
                "responses_model",
                "responses_tools",
                "responses_instructions",
                "bridge_model",
                "bridge_tools",
                "bridge_instructions",
                "auth_binding",
                "self_hosted_server_id",
                "provider_params",
                "tools",
                "instructions",
                "member_id",
                "session_id",
            }.intersection(kwargs)
            if forbidden:
                field = sorted(forbidden)[0]
                raise ValueError(
                    f"experimental live/open does not accept {field}"
                )
            capabilities = await self.capabilities()
            advertised_feature_capabilities = capabilities.feature_capabilities
            if not supports_live_execution_identity_v1(
                capabilities.feature_capabilities
            ):
                raise CapabilityUnavailableError(
                    f"capability {LIVE_EXECUTION_IDENTITY_V1} is not available",
                    method="meta/live/open",
                    data={"capability": LIVE_EXECUTION_IDENTITY_V1},
                )
            if "model" in kwargs or "provider" in kwargs:
                raise ValueError(
                    "execution_identity conflicts with legacy top-level model/provider"
                )
            params.update(live_open_execution_identity_params(execution_identity))
        raw = await self._runtime._rpc("meta/live/open", params)
        if not isinstance(raw, dict):
            raise ValueError("meta/live/open returned a non-object channel handle")
        if execution_identity is not None:
            pending = PendingLiveChannelHandle.from_dict(raw)
            if pending.target_identity != identity:
                raise ValueError(
                    "strict meta/live/open returned a different target identity"
                )
            if not supports_live_execution_mode(
                advertised_feature_capabilities or [], pending.execution_mode
            ):
                raise CapabilityUnavailableError(
                    "resolved live execution mode is not advertised",
                    method="meta/live/open",
                    data={"execution_mode": pending.execution_mode},
                )
            return pending
        if "target_identity" not in raw:
            raw = {**raw, "target_identity": identity}
        return LiveChannelHandle.from_dict(raw)

    async def live_playback_owner_register(
        self, pending: PendingLiveChannelHandle
    ) -> LivePlaybackOwnerReadiness:
        """Register local gated playback before WebRTC answer acceptance."""
        raw = await self._runtime._rpc(
            "meta/live/playback_owner/register",
            {
                "identity": pending.target_identity,
                "channel_id": pending.channel_id,
                "pending_receipt": pending.pending_receipt,
            },
        )
        if not isinstance(raw, dict):
            raise ValueError("playback owner registration returned a non-object")
        readiness = LivePlaybackOwnerReadiness.from_dict(raw)
        if readiness.channel_id != pending.channel_id:
            raise ValueError("playback owner readiness channel mismatch")
        return readiness

    async def live_playback_owner_revoke(
        self,
        pending: PendingLiveChannelHandle,
        readiness: LivePlaybackOwnerReadiness,
        active: ActiveLiveChannelHandle | None = None,
    ) -> ExperimentalLiveChannelStatus:
        """Revoke one exact pending or active local playback owner."""
        if readiness.channel_id != pending.channel_id:
            raise ValueError("playback owner readiness channel mismatch")
        params: dict[str, Any] = {
            "identity": pending.target_identity,
            "channel_id": pending.channel_id,
            "pending_receipt": pending.pending_receipt,
            "readiness_receipt": readiness.readiness_receipt,
        }
        if active is not None:
            active = _require_active_live_handle(active)
            if (
                active.channel_id != pending.channel_id
                or active.target_identity != pending.target_identity
                or active.execution_mode != pending.execution_mode
            ):
                raise ValueError("active playback owner does not match pending custody")
            params["activation_receipt"] = active.activation_receipt
        raw = await self._runtime._rpc(
            "meta/live/playback_owner/revoke",
            params,
        )
        if not isinstance(raw, dict):
            raise ValueError("playback owner revoke returned a non-object phase")
        status = ExperimentalLiveChannelStatus.from_dict(raw)
        if status.phase != "revoked":
            raise ValueError("playback owner revoke did not return revoked custody")
        return status

    async def live_experimental_status(
        self,
        handle: PendingLiveChannelHandle | ActiveLiveChannelHandle,
    ) -> ExperimentalLiveChannelStatus:
        params: dict[str, Any] = {
            "identity": handle.target_identity,
            "channel_id": handle.channel_id,
        }
        if isinstance(handle, PendingLiveChannelHandle):
            params["pending_receipt"] = handle.pending_receipt
        else:
            params["activation_receipt"] = handle.activation_receipt
        raw = await self._runtime._rpc("meta/live/status", params)
        if not isinstance(raw, dict):
            raise ValueError("meta/live/status returned a non-object phase")
        status = ExperimentalLiveChannelStatus.from_dict(raw)
        if status.handle is not None:
            if (
                status.handle.channel_id != handle.channel_id
                or status.handle.target_identity != handle.target_identity
                or status.handle.execution_mode != handle.execution_mode
            ):
                raise ValueError("active live handle does not match pending custody")
        return status

    async def live_connect(
        self,
        identity: str,
        execution_identity: LiveExecutionIdentityV1,
        playback_owner: LivePlaybackOwner,
        *,
        transport: str = "webrtc",
        activation_poll_interval: float = 0.05,
        activation_attempts: int = 200,
        **kwargs: Any,
    ) -> ActiveLiveChannelConnection:
        """Open and activate one experimental WebRTC channel in custody order.

        The method returns only after generated active authority exists and the
        local playback owner has been told it may release gated media.
        """
        if execution_identity is None:
            raise ValueError("live_connect requires an execution_identity")
        if activation_poll_interval < 0:
            raise ValueError("activation_poll_interval must be non-negative")
        if activation_attempts <= 0:
            raise ValueError("activation_attempts must be positive")
        pending: PendingLiveChannelHandle | None = None
        try:
            opened = await self.live_open_typed(
                identity, execution_identity, transport=transport, **kwargs
            )
            if not isinstance(opened, PendingLiveChannelHandle):
                raise ValueError("experimental live/open did not return a pending handle")
            pending = opened
            if pending.transport.transport != "webrtc" or pending.transport.token is None:
                raise ValueError("experimental live/open did not return a WebRTC bootstrap")
            offer_sdp = await playback_owner.prepare(pending)
            if not isinstance(offer_sdp, str) or not offer_sdp.strip():
                raise ValueError("playback owner returned an invalid SDP offer")
            readiness = await self.live_playback_owner_register(pending)
            answer_sdp = await self.live_webrtc_answer_pending(
                pending, readiness, offer_sdp
            )
            await playback_owner.accept_answer(answer_sdp)
            for _ in range(activation_attempts):
                status = await self.live_experimental_status(pending)
                if status.phase == "active" and status.handle is not None:
                    await playback_owner.activate(status.handle)
                    active = status.handle
                    revocation_task: asyncio.Task[ExperimentalLiveChannelStatus] | None = None

                    async def owner_lost() -> ExperimentalLiveChannelStatus:
                        nonlocal revocation_task
                        if revocation_task is None:
                            revocation_task = asyncio.create_task(
                                self.live_playback_owner_revoke(
                                    pending, readiness, active
                                )
                            )
                        revoked = await asyncio.shield(revocation_task)
                        try:
                            await playback_owner.abort()
                        except Exception as error:
                            _log.warning(
                                "local playback owner cleanup failed after revoke: %s",
                                error,
                            )
                        return revoked

                    connection = ActiveLiveChannelConnection(
                        active,
                        pending.pending_receipt,
                        readiness.readiness_receipt,
                        owner_lost,
                    )
                    wait_for_loss = getattr(playback_owner, "wait_for_loss", None)
                    if callable(wait_for_loss):
                        async def supervise_owner_loss() -> None:
                            try:
                                await wait_for_loss()
                            except BaseException:
                                pass
                            try:
                                await connection.owner_lost()
                            except Exception as error:
                                _log.error(
                                    "failed to revoke lost playback owner: %s",
                                    error,
                                )

                        asyncio.create_task(supervise_owner_loss())
                    return connection
                if status.phase in {"revoked", "closed"}:
                    raise RuntimeError(
                        f"experimental live channel {status.phase} before activation"
                    )
                await asyncio.sleep(activation_poll_interval)
            raise TimeoutError("experimental live channel did not activate")
        except BaseException:
            try:
                await playback_owner.abort()
            finally:
                if pending is not None:
                    try:
                        await self.live_close(pending)
                    except Exception:
                        pass
            raise

    async def live_webrtc_answer(
        self, channel_id: str, token: str, offer_sdp: str
    ) -> str:
        """Complete the one-use WebRTC signaling bootstrap for a live channel."""
        raw = await self._runtime._rpc(
            "live/webrtc/answer",
            {"channel_id": channel_id, "token": token, "offer_sdp": offer_sdp},
        )
        if not isinstance(raw, dict) or not isinstance(raw.get("answer_sdp"), str):
            raise ValueError("live/webrtc/answer returned an invalid answer")
        return raw["answer_sdp"]

    async def live_webrtc_answer_pending(
        self,
        pending: PendingLiveChannelHandle,
        readiness: LivePlaybackOwnerReadiness,
        offer_sdp: str,
    ) -> str:
        """Answer only under exact pending and playback-owner readiness custody."""
        if readiness.channel_id != pending.channel_id:
            raise ValueError("playback owner readiness channel mismatch")
        raw = await self._runtime._rpc(
            "live/webrtc/answer",
            {
                "identity": pending.target_identity,
                "channel_id": pending.channel_id,
                "pending_receipt": pending.pending_receipt,
                "readiness_receipt": readiness.readiness_receipt,
                "token": pending.transport.token,
                "offer_sdp": offer_sdp,
            },
        )
        if not isinstance(raw, dict) or not isinstance(raw.get("answer_sdp"), str):
            raise ValueError("live/webrtc/answer returned an invalid answer")
        return raw["answer_sdp"]

    async def live_replacement_required(
        self, active: ActiveLiveChannelHandle
    ) -> LiveReplacementRequired:
        """Read pending replacement signaling under current active authority.

        This method never answers the offer or starts renegotiation
        automatically. A lost response can be retried until the fresh channel
        binds, after which the pending bootstrap disappears.
        """
        active = _require_active_live_handle(active)
        raw = await self._runtime._rpc(
            "meta/live/replacement_required",
            {
                "identity": active.target_identity,
                "channel_id": active.channel_id,
                "activation_receipt": active.activation_receipt,
            },
        )
        if not isinstance(raw, dict):
            raise ValueError(
                "meta/live/replacement_required returned a non-object result"
            )
        return LiveReplacementRequired.from_dict(raw)

    async def live_outputs(
        self,
        active: ActiveLiveChannelHandle,
        *,
        capacity: int = 16,
    ) -> AsyncIterator[LiveAssistantOutputAddress]:
        """Yield opaque output addresses with bounded, loss-intolerant delivery.

        The iterator must be active before output begins. Queue overflow or a
        missing consumer rejects the server callback. Closing the iterator
        closes the exact channel so pending output remains Unmeasured.
        """
        active = _require_active_live_handle(active)
        queue = self._runtime._dispatcher.register_live_output_queue(
            active.channel_id, capacity
        )
        try:
            while True:
                yield await queue.get()
        finally:
            self._runtime._dispatcher.unregister_live_output_queue(
                active.channel_id, queue
            )
            await self.live_close(active)

    async def live_playback_complete(
        self,
        active: ActiveLiveChannelHandle,
        output: LiveAssistantOutputAddress,
    ) -> LivePlaybackCompleteResult:
        """Report measured playback completion for an exact opaque output."""
        active = _require_active_live_handle(active)
        if output.channel_id != active.channel_id:
            raise ValueError("assistant output does not belong to active channel")
        raw = await self._runtime._rpc(
            "meta/live/playback_complete",
            {
                "identity": active.target_identity,
                "channel_id": active.channel_id,
                "activation_receipt": active.activation_receipt,
                "output_id": output.output_id,
            },
        )
        if not isinstance(raw, dict):
            raise ValueError(
                "meta/live/playback_complete returned a non-object result"
            )
        return LivePlaybackCompleteResult.from_dict(raw)

    async def live_status(self, identity: str, **kwargs: Any) -> dict[str, Any]:
        """Status of the member's live channel (open/closed, channel id)."""
        params: dict[str, Any] = {"identity": identity, **kwargs}
        raw = await self._runtime._rpc("meta/live/status", params)
        return raw if isinstance(raw, dict) else {}

    async def live_close(
        self,
        handle: str | PendingLiveChannelHandle | ActiveLiveChannelHandle,
        **kwargs: Any,
    ) -> dict[str, Any]:
        """Close an ordinary channel ID or an exact experimental handle."""
        if isinstance(handle, PendingLiveChannelHandle):
            params: dict[str, Any] = {
                "identity": handle.target_identity,
                "channel_id": handle.channel_id,
                "pending_receipt": handle.pending_receipt,
                **kwargs,
            }
        elif isinstance(handle, ActiveLiveChannelHandle):
            params = {
                "identity": handle.target_identity,
                "channel_id": handle.channel_id,
                "activation_receipt": handle.activation_receipt,
                **kwargs,
            }
        else:
            params = {"channel_id": handle, **kwargs}
        raw = await self._runtime._rpc("meta/live/close", params)
        return raw if isinstance(raw, dict) else {}

    async def live_send_input_image(
        self,
        identity: str,
        idempotency_key: str,
        mime: str,
        data_base64: str,
        **kwargs: Any,
    ) -> dict[str, Any]:
        """Send a still image into the member's open live channel (meerkat
        0.7.27+).  ``idempotency_key`` must be caller-stable within the
        session — retries with the same key are exact-retry deduplicated.
        """
        params: dict[str, Any] = {
            "identity": identity,
            "chunk": {
                "kind": "image",
                "idempotency_key": idempotency_key,
                "mime": mime,
                "data": data_base64,
            },
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/live/send_input", params)
        return raw if isinstance(raw, dict) else {}

    async def live_refresh(self, identity: str, **kwargs: Any) -> dict[str, Any]:
        """Push refreshed mutable config (instructions/tools/audio) into an
        open live channel without rebuilding the transport.  Model/provider
        swaps require close + reopen."""
        params: dict[str, Any] = {"identity": identity, **kwargs}
        raw = await self._runtime._rpc("meta/live/refresh", params)
        return raw if isinstance(raw, dict) else {}

    async def live_truncate(
        self,
        active: ActiveLiveChannelHandle,
        output: LiveAssistantOutputAddress,
        audio_played_ms: int,
        **kwargs: Any,
    ) -> dict[str, Any]:
        """Truncate an exact opaque output at measured playback progress."""
        active = _require_active_live_handle(active)
        if output.channel_id != active.channel_id:
            raise ValueError("assistant output does not belong to active channel")
        params: dict[str, Any] = {
            "identity": active.target_identity,
            "channel_id": active.channel_id,
            "activation_receipt": active.activation_receipt,
            "output_id": output.output_id,
            "audio_played_ms": audio_played_ms,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/live/truncate", params)
        return raw if isinstance(raw, dict) else {}

    async def live_refresh_active(
        self, active: ActiveLiveChannelHandle, **kwargs: Any
    ) -> dict[str, Any]:
        active = _require_active_live_handle(active)
        params = {
            "identity": active.target_identity,
            "channel_id": active.channel_id,
            "activation_receipt": active.activation_receipt,
            **kwargs,
        }
        raw = await self._runtime._rpc("meta/live/refresh", params)
        return raw if isinstance(raw, dict) else {}

    async def live_send_input_image_active(
        self,
        active: ActiveLiveChannelHandle,
        idempotency_key: str,
        mime: str,
        data_base64: str,
    ) -> dict[str, Any]:
        active = _require_active_live_handle(active)
        raw = await self._runtime._rpc(
            "meta/live/send_input",
            {
                "identity": active.target_identity,
                "channel_id": active.channel_id,
                "activation_receipt": active.activation_receipt,
                "chunk": {
                    "kind": "image",
                    "idempotency_key": idempotency_key,
                    "mime": mime,
                    "data": data_base64,
                },
            },
        )
        return raw if isinstance(raw, dict) else {}

    async def live_commit_input_active(
        self, active: ActiveLiveChannelHandle, **kwargs: Any
    ) -> dict[str, Any]:
        active = _require_active_live_handle(active)
        raw = await self._runtime._rpc(
            "meta/live/commit_input",
            {
                "identity": active.target_identity,
                "channel_id": active.channel_id,
                "activation_receipt": active.activation_receipt,
                **kwargs,
            },
        )
        return raw if isinstance(raw, dict) else {}

    async def live_interrupt_active(
        self, active: ActiveLiveChannelHandle
    ) -> dict[str, Any]:
        active = _require_active_live_handle(active)
        raw = await self._runtime._rpc(
            "meta/live/interrupt",
            {
                "identity": active.target_identity,
                "channel_id": active.channel_id,
                "activation_receipt": active.activation_receipt,
            },
        )
        return raw if isinstance(raw, dict) else {}

    # -----------------------------------------------------------------
    # Cross-mob operations
    # -----------------------------------------------------------------

    async def wire_cross_mob(
        self,
        local_member_id: str,
        remote_member_id: str,
        remote_handle: "MobHandle",
    ) -> None:
        """Wire a local member to a member on another mob handle, both ways.

        After it returns, the two members can send each other ordinary peer
        messages with their comms ``send`` tool. It reads ``peer_info`` on
        both sides and calls ``wire_local`` on each side:

        - **Two gateways (two processes).** Every ``MetaRuntime`` starts its
          own gateway process, so this is the usual case. Give the members
          of BOTH gateways a socket endpoint (``member_comms_tcp()`` on each
          builder). ``peer_info`` then reports each member's
          ``dialable_address`` and ``pubkey_b64``, and each side is wired to
          the other by that address and key.
        - **One process.** When either answer has no ``dialable_address``,
          each side is wired by the in-process address with no key. That
          works when one process hosts both mobs (a host application that
          composes both runtimes): the gateway takes the member's key from
          its own registration and installs the route with the trust.
          Otherwise the first ``wire_local`` is refused in plain words (the
          member is not a live member of a mob in that process) and nothing
          is wired.

        When the second ``wire_local`` is refused, the first side is undone
        with ``unwire_local`` and the refusal is raised. A side that was
        already wired to that peer before the call is left as it was.

        **Calling it again.** For a pair that is already wired with the same
        endpoints the call succeeds and changes nothing. A wire is never
        replaced: when a side is already wired to that peer name with
        another endpoint (another address, or another key after a respawn),
        its ``wire_local`` is refused in plain words and nothing changes.
        Call ``unwire_local`` on both sides first, each with the other
        member's current ``peer_info``, then wire again.

        A member of a stopped mob still accepts a message through a wire;
        it is handed the message when its mob resumes.

        **What a wire survives.** Between two gateways, a wire survives a
        gateway restart on persistent state only when each wired member's
        ``dialable_address`` is the same after the restart. A member whose
        address changed is restored ``broken``, and its wires are dead. To
        recover:

        1. ``respawn_member`` the broken member. It comes back active with
           its new address, and on a fresh conversation: a respawn starts
           the member on a new session.
        2. ``unwire_local`` on the other gateway, with the respawned
           member's current ``peer_info``.
        3. ``unwire_local`` on the restarted gateway, with the other
           member's current ``peer_info``.
        4. ``wire_cross_mob`` again.

        Args:
            local_member_id: Member on this mob to wire.
            remote_member_id: Member on the remote mob to wire.
            remote_handle: MobHandle for the remote mob.
        """
        local_info = await self.peer_info(local_member_id)
        remote_info = await remote_handle.peer_info(remote_member_id)
        by_socket = all(
            info.get("dialable_address") and info.get("pubkey_b64")
            for info in (local_info, remote_info)
        )

        def describe(info: dict[str, str]) -> tuple[str, str, str, str | None]:
            if by_socket:
                return (
                    info["comms_name"],
                    info["peer_id"],
                    info["dialable_address"],
                    info["pubkey_b64"],
                )
            return info["comms_name"], info["peer_id"], info["address"], None

        def wake_contact_of(info: dict[str, str]) -> dict[str, str] | None:
            # The wake contact a gateway gives with a socket member's
            # endpoint: four values, present together or not at all (an
            # older gateway gives none, and none is passed on).
            if by_socket and all(info.get(name) for name in _WAKE_CONTACT_KEYS):
                return {name: info[name] for name in _WAKE_CONTACT_KEYS}
            return None

        remote_name, remote_peer_id, remote_address, remote_key = describe(remote_info)
        local_name, local_peer_id, local_address, local_key = describe(local_info)
        # A side that is wired to this peer already is not this call's to
        # undo: a refused second side must leave it as it was.
        wired_before = remote_name in (await self.get_member(local_member_id)).wired_to
        await self.wire_local(
            local_member_id,
            remote_name,
            remote_peer_id,
            remote_address,
            remote_pubkey_b64=remote_key,
            remote_wake_contact=wake_contact_of(remote_info),
        )
        try:
            await remote_handle.wire_local(
                remote_member_id,
                local_name,
                local_peer_id,
                local_address,
                remote_pubkey_b64=local_key,
                remote_wake_contact=wake_contact_of(local_info),
            )
        except Exception:
            if wired_before:
                raise
            # Best-effort rollback: undo the local wire with the parameters
            # it was made with. The gateway removes the trust and the route
            # it installed with it.
            try:
                await self.unwire_local(
                    local_member_id,
                    remote_name,
                    remote_peer_id,
                    remote_address,
                    remote_pubkey_b64=remote_key,
                )
            except Exception:
                pass
            raise

    async def send_cross_mob(
        self,
        remote_member_id: str,
        remote_handle: "MobHandle",
        message: str | None = None,
        *,
        content: list[dict[str, Any]] | None = None,
    ) -> SendMessageResult:
        """Send a message to a member on another mob handle.

        This is an app-level injection — the remote agent receives the
        message but does not know the sender. For agent-to-agent
        communication with sender identity and reply path, use
        ``wire_cross_mob()`` to set up peering, then agents communicate
        directly via their comms ``send`` tool.

        Args:
            remote_member_id: Target member on the remote mob.
            remote_handle: MobHandle for the remote mob.
            message: Plain text message.
            content: Multimodal content blocks.
        """
        return await remote_handle.send(remote_member_id, message, content=content)

    async def list_external_mobs(self) -> list:
        """List known external mobs from the contact directory."""
        from .types import CrossMobContactEntry

        raw = await self._runtime._rpc("meta/cross_mob/directory")
        mobs = raw.get("mobs", []) if isinstance(raw, dict) else []
        return [CrossMobContactEntry.from_dict(m) for m in mobs]

    async def peer_info(self, member_id: str) -> dict[str, str]:
        """Get comms peer info for a local member.

        Returns ``{"member_id", "mob_id", "comms_name", "peer_id", "address",
        "pubkey_b64"}`` and, for a member with a socket endpoint
        (``member_comms_tcp()`` on the builder), ``"dialable_address"``.
        ``address`` is the in-process address, which reaches the member only
        from the same process. ``pubkey_b64`` is the member's own transport
        key (standard base64). ``dialable_address`` is left out, never null,
        when the member has no socket endpoint. A gateway older than 0.9.15
        answers neither ``pubkey_b64`` nor ``dialable_address``.
        Used to build peer specs for cross-mob wiring via ``wire_local``.
        """
        raw = await self._runtime._rpc(
            "meta/cross_mob/peer_info",
            {"member_id": member_id},
        )
        return raw if isinstance(raw, dict) else {}

    async def peer_pubkey(self) -> str:
        """Return the local gateway's Ed25519 signing pubkey, base64.

        Used to bootstrap trust before populating a peer meta's
        contact directory with this gateway's pubkey. It is the GATEWAY's
        key, not a member's: a ``wire_local`` descriptor takes the member's
        key from :meth:`peer_info`. Raises
        :class:`CapabilityUnavailableError` from the underlying
        transport if the local gateway is inproc-only and never
        configured a keypair.
        """
        raw = await self._runtime._rpc("meta/peer_pubkey")
        if isinstance(raw, dict):
            value = raw.get("pubkey_b64")
            if isinstance(value, str):
                return value
        return ""

    async def wire_local(
        self,
        local_member_id: str,
        remote_comms_name: str,
        remote_peer_id: str,
        remote_address: str,
        *,
        remote_pubkey_b64: str | None = None,
        remote_wake_contact: Mapping[str, str] | None = None,
    ) -> None:
        """Wire a local member to a remote peer (local side only).

        :meth:`wire_cross_mob` makes these calls for both sides; call this
        directly only to wire one side yourself.

        Two gateways (two processes), each member with a socket endpoint::

            a_info = await core.peer_info("research")
            b_info = await gw.peer_info("calendar")

            # Each side names the other by its dialable address and its own key
            await core.wire_local(
                "research", b_info["comms_name"], b_info["peer_id"],
                b_info["dialable_address"], remote_pubkey_b64=b_info["pubkey_b64"],
            )
            await gw.wire_local(
                "calendar", a_info["comms_name"], a_info["peer_id"],
                a_info["dialable_address"], remote_pubkey_b64=a_info["pubkey_b64"],
            )

        ``remote_pubkey_b64`` is the MEMBER's transport key from
        ``peer_info`` (the peer id is derived from it), never the gateway
        key of :meth:`peer_pubkey`. The gateway refuses a socket address
        without a key.

        One process hosting both mobs: pass ``peer_info``'s ``address`` (the
        in-process address) and no key. The gateway takes the key of a live
        member of another mob in its own process from that member's
        registration, and installs the route with the trust. A member that
        process does not have is refused in plain words. When the member may
        not be running (a mob built again over its state builds a member on
        its first message), pass ``pubkey_b64`` from its ``peer_info`` as
        well: the wire then needs no running member and starts none. Once
        both mobs hold the edge, a peer message to a member that is not
        running is handed to that member's own mob, which starts it.

        ``remote_wake_contact`` is the peer mob's wake contact, for a peer
        with a socket endpoint: the four ``wake_contact_*`` values of its
        ``peer_info`` answer, passed on as they were given (all four, or
        leave it out). With it, a message to that peer while it is not
        built asks the contact once and the peer's mob builds it. The
        contact gets no trust.
        """
        params: dict[str, str] = {
            "local_member_id": local_member_id,
            "remote_comms_name": remote_comms_name,
            "remote_peer_id": remote_peer_id,
            "remote_address": remote_address,
        }
        if remote_pubkey_b64 is not None:
            params["remote_pubkey_b64"] = remote_pubkey_b64
        if remote_wake_contact is not None:
            # The four ``wake_contact_*`` values of the peer's ``peer_info``,
            # passed on as they were given.
            for name in _WAKE_CONTACT_KEYS:
                params[f"remote_{name}"] = remote_wake_contact[name]
        await self._runtime._rpc("meta/cross_mob/wire_local", params)

    async def unwire_local(
        self,
        local_member_id: str,
        remote_comms_name: str,
        remote_peer_id: str,
        remote_address: str,
        *,
        remote_pubkey_b64: str | None = None,
    ) -> None:
        """Undo a wire_local — unwire a local member from a previously wired peer (local side only)."""
        params: dict[str, str] = {
            "local_member_id": local_member_id,
            "remote_comms_name": remote_comms_name,
            "remote_peer_id": remote_peer_id,
            "remote_address": remote_address,
        }
        if remote_pubkey_b64 is not None:
            params["remote_pubkey_b64"] = remote_pubkey_b64
        await self._runtime._rpc("meta/cross_mob/unwire_local", params)

    # -----------------------------------------------------------------
    # Rich member inspection
    # -----------------------------------------------------------------

    async def member_status(self, member_id: str) -> RichMemberSnapshot:
        """Return rich execution status for a member."""
        from .types import RichMemberSnapshot
        raw = await self._runtime._rpc("meta/member_status", {"member_id": member_id})
        return RichMemberSnapshot.from_dict(raw)

    async def identity_resolved_tools(self, identity: str) -> list[str]:
        """Return the tools currently visible to an identity's live session."""
        raw = await self._runtime._rpc(
            "meta/identity/resolved_tools",
            {"identity": identity},
        )
        return [str(tool) for tool in raw.get("tools", [])]

    async def identity_resolved_tools_detail(self, identity: str):
        """Return the full resolved-tools diagnostic payload for an identity.

        A member live in this process answers its live session's tools
        (``tools_source`` ``"live"``). A member that is not materialized
        answers, without being woken, the tools its last build on its session
        had (``"recorded"``, with the record's ``record_revision`` and
        ``published_at_ms``), or ``"no_build_recorded"`` with empty ``tools``
        when no build of it is recorded yet. ``session_id`` is returned in
        every case.
        """
        from .types import IdentityResolvedToolsResult
        raw = await self._runtime._rpc(
            "meta/identity/resolved_tools",
            {"identity": identity},
        )
        return IdentityResolvedToolsResult.from_dict(raw)

    async def identity_warm(self, identity: str):
        """Materialize an identity's member without a turn and record its tools.

        Calls ``meta/identity/warm``: the member is built (no input is
        delivered and nothing is added to its transcript), and its live tools
        are written to its tool record, so a later
        ``identity_resolved_tools_detail`` answers them without a wake. Returns
        once the member is live and the record is written; a member that is
        already live is not built again. Raises the gateway's typed refusal
        when the member cannot be materialized.
        """
        from .types import IdentityWarmResult
        raw = await self._runtime._rpc("meta/identity/warm", {"identity": identity})
        return IdentityWarmResult.from_dict(raw)

    async def identity_routing_status(self, identity: str):
        """Return meerkat's typed model-routing status for an identity's session.

        Raises through the transport if the runtime machine does not hold the
        session; an absent status is deliberately not softened into an empty
        one, because an empty status is indistinguishable on the wire from a
        genuinely pre-hydration session.
        """
        from .types import IdentityRoutingStatusResult
        raw = await self._runtime._rpc(
            "meta/identity/routing_status",
            {"identity": identity},
        )
        return IdentityRoutingStatusResult.from_dict(raw)

    async def force_cancel_member(self, member_id: str) -> None:
        """Force-cancel a running member immediately.

        A mob refusal raises with meerkat's typed code and data; a member
        whose runtime registration must be reloaded first raises
        :class:`MemberReloadRequiredError`.
        """
        await self._runtime._rpc("meta/force_cancel_member", {"member_id": member_id})

    async def stop_member_run(
        self, member_id: str, run_id: str, *, reason: str
    ) -> MemberRunStopReceipt:
        """Stop one exact run of a member (meerkat's run-fenced Stop).

        The member's runtime stops ``run_id`` and terminalizes every input
        already bound to it, including durable steers that joined the run.
        Returns the typed :class:`MemberRunStopReceipt` (``stopped`` with
        contributors, ``not_current``, or ``not_stoppable``). Raises
        ``ValueError`` on a malformed receipt.
        """
        raw = await self._runtime._rpc(
            "meta/stop_member_run",
            {"member_id": member_id, "run_id": run_id, "reason": reason},
        )
        receipt = raw.get("receipt") if isinstance(raw, dict) else None
        return MemberRunStopReceipt.from_dict(receipt)

    # -----------------------------------------------------------------
    # Helper convenience
    # -----------------------------------------------------------------

    async def spawn_helper(
        self,
        agent_identity: str,
        task: str,
        *,
        result_label: str,
        max_text_bytes: int,
        role: str | None = None,
        runtime_mode: str | None = None,
        backend: str | None = None,
        transport_timeout: float | None = None,
    ) -> HelperResult:
        """Spawn a short-lived helper member and return its bounded result.

        ``result_label`` and ``max_text_bytes`` are required by meerkat
        0.8.22's exact helper contract; the byte bound is validated
        upstream before admission.

        The gateway replies only after it has provisioned the helper, the
        helper's turn has finished and its retirement has been attempted, and
        it sets no deadline of its own on any of that. ``transport_timeout``
        (seconds) sets how long this call waits for the reply; it defaults to
        the transport's request timeout (60 seconds for the stock transport).
        Size it for all three steps, with margin. It bounds only this client's
        wait: it is not sent to the gateway, and the helper is not stopped
        when the wait runs out.

        When the wait runs out, the stock transport raises
        ``RuntimeError("persistent transport: timeout after <n>s waiting for
        response")`` and the helper's outcome is unknown: it may still be
        running and may still finish, and its reply is dropped. Do not retry
        blindly; reconcile the original helper's status and effects first. A
        retry under a fresh ``agent_identity`` is a new operation that starts
        another helper: it neither cancels nor deduplicates the first. A retry
        under the same ``agent_identity`` queues behind the first helper on
        identity-first gateways.
        """
        from .types import HelperResult
        params: dict[str, Any] = {
            "agent_identity": agent_identity,
            "task": task,
            "result_label": result_label,
            "max_text_bytes": max_text_bytes,
        }
        options: dict[str, Any] = {}
        if role is not None:
            options["role"] = role
        if runtime_mode is not None:
            options["runtime_mode"] = runtime_mode
        if backend is not None:
            options["backend"] = backend
        if options:
            params["options"] = options
        raw = await self._runtime._rpc(
            "meta/spawn_helper",
            params,
            transport_timeout=transport_timeout,
        )
        return HelperResult.from_dict(raw)

    async def fork_helper(
        self,
        source_member_id: str,
        agent_identity: str,
        task: str,
        *,
        result_label: str,
        max_text_bytes: int,
        fork_context: dict | None = None,
        role: str | None = None,
        runtime_mode: str | None = None,
        backend: str | None = None,
        transport_timeout: float | None = None,
    ) -> HelperResult:
        """Fork a helper from an existing member's context.

        ``result_label`` and ``max_text_bytes`` are required by meerkat
        0.8.22's exact helper contract; the byte bound is validated
        upstream before admission.

        ``transport_timeout`` works as in :meth:`spawn_helper`: it bounds only
        this client's wait for the forked helper's result, and the same sizing
        applies. When it runs out the forked helper's outcome is unknown and it
        may still be running; the retry advice of :meth:`spawn_helper` applies.
        """
        from .types import HelperResult
        params: dict[str, Any] = {
            "source_member_id": source_member_id,
            "agent_identity": agent_identity,
            "task": task,
            "result_label": result_label,
            "max_text_bytes": max_text_bytes,
        }
        if fork_context is not None:
            params["fork_context"] = fork_context
        options: dict[str, Any] = {}
        if role is not None:
            options["role"] = role
        if runtime_mode is not None:
            options["runtime_mode"] = runtime_mode
        if backend is not None:
            options["backend"] = backend
        if options:
            params["options"] = options
        raw = await self._runtime._rpc(
            "meta/fork_helper",
            params,
            transport_timeout=transport_timeout,
        )
        return HelperResult.from_dict(raw)

    # -----------------------------------------------------------------
    # Session attachment
    # -----------------------------------------------------------------

    async def attach_session(
        self,
        role: str,
        agent_identity: str,
        session_id: str,
    ) -> RichMemberSnapshot:
        """Attach a member to an existing session (resume mode)."""
        from .types import RichMemberSnapshot
        params: dict[str, Any] = {
            "role": role,
            "agent_identity": agent_identity,
            "session_id": session_id,
        }
        raw = await self._runtime._rpc("meta/attach_existing_session", params)
        return RichMemberSnapshot.from_dict(raw)

    # -----------------------------------------------------------------
    # Flow lifecycle
    # -----------------------------------------------------------------

    async def cancel_flow(self, run_id: str) -> None:
        """Cancel a running flow by run ID."""
        await self._runtime._rpc("meta/cancel_flow", {"run_id": run_id})

    async def flow_status(self, run_id: str) -> MobRunSnapshot | None:
        """Get flow run status. Returns None if run not found."""
        from .types import MobRunSnapshot
        raw = await self._runtime._rpc("meta/flow_status", {"run_id": run_id})
        if raw is None:
            return None
        if isinstance(raw, dict) and raw.get("status") == "not_found":
            return None
        return MobRunSnapshot.from_dict(raw)

    async def list_flows(self) -> list[str]:
        """List all configured flow IDs in this mob definition.

        Relays meerkat 0.6's ``MobHandle::list_flows``. Returns the flow IDs
        declared by the mob's ``[flows.*]`` tables, in unspecified order.
        """
        raw = await self._runtime._rpc("meta/list_flows")
        if isinstance(raw, dict):
            flows = raw.get("flows", [])
        elif isinstance(raw, list):
            flows = raw
        else:
            flows = []
        return [str(flow_id) for flow_id in flows]

    async def list_runs(self, flow_id: str | None = None) -> list[MobRun]:
        """List flow runs for this mob.

        Relays ``MobHandle::list_runs``. When ``flow_id`` is given,
        only runs for that flow are returned. The returned :class:`MobRun`
        carries the full meerkat ledger projection — ``step_ledger``,
        ``failure_ledger``, ``frames``, ``loops``, ``loop_iteration_ledger``,
        ``flow_state``, ``activation_params``, etc. — verbatim from the
        on-the-wire JSON.
        """
        from .types import MobRun
        params: dict[str, Any] = {}
        if flow_id is not None:
            params["flow_id"] = flow_id
        raw = await self._runtime._rpc("meta/list_runs", params)
        runs: list[Any] = []
        if isinstance(raw, dict):
            maybe = raw.get("runs")
            if isinstance(maybe, list):
                runs = maybe
        elif isinstance(raw, list):
            runs = raw
        return [MobRun.from_dict(r) for r in runs if isinstance(r, dict)]

    async def run_flow(
        self,
        flow_id: str,
        params: Any = None,
        *,
        role_targets: Mapping[str, Sequence[str]] | None = None,
        idempotency_key: str | None = None,
    ) -> str:
        """Start a flow run and return its run ID.

        Relays meerkat 0.6's ``MobHandle::run_flow``. ``params`` is forwarded
        verbatim as the flow's activation params (any JSON value, defaults to
        ``None``). The returned ``run_id`` can be passed to
        :meth:`flow_status` and :meth:`cancel_flow`.

        ``role_targets`` binds every role the flow's steps use to existing
        members of this mob, for example ``{"reviewer": ["rev-a1",
        "rev-a2"]}``. Each step then dispatches only to the bound members of
        its role that are still active, never to another member of the role,
        and the run fails (``insufficient_targets``) when they can no longer
        meet the step's collection policy. The gateway must advertise the
        ``flow_role_targets`` feature capability: without it this raises
        :class:`CapabilityUnavailableError` and starts nothing, since an
        older gateway would ignore the binding and run the flow role-wide. A
        binding the mob refuses raises :class:`FlowRoleTargetsRefusedError`.
        A run the gateway started without echoing the same binding is
        canceled, and :class:`FlowRoleTargetsNotAppliedError` is raised.

        ``idempotency_key`` admits the run once under a caller key: a replay
        with the same key, ``params`` and ``role_targets`` returns the same
        run, also when the first answer was lost, and the same key with other
        params or another binding raises
        :class:`FlowRunIdempotencyConflictError` without a second run. The
        gateway must advertise the ``flow_run_idempotency_key`` feature
        capability: without it this raises :class:`CapabilityUnavailableError`
        and starts nothing, since an older gateway would ignore the key.
        """
        rpc_params: dict[str, Any] = {"flow_id": flow_id, "params": params}
        requested: dict[str, list[str]] | None = None
        if role_targets is not None:
            requested = _role_targets_request(role_targets)
        if idempotency_key is not None and not isinstance(idempotency_key, str):
            raise TypeError("idempotency_key must be a string")
        if requested is not None or idempotency_key is not None:
            capabilities = await self.capabilities()
            missing = None
            if requested is not None and not supports_flow_role_targets(capabilities):
                missing = FLOW_ROLE_TARGETS
            elif idempotency_key is not None and not supports_flow_run_idempotency_key(
                capabilities
            ):
                missing = FLOW_RUN_IDEMPOTENCY_KEY
            if missing is not None:
                raise CapabilityUnavailableError(
                    f"capability {missing} is not available",
                    method="meta/run_flow",
                    data={"capability": missing},
                )
        if requested is not None:
            rpc_params["role_targets"] = requested
        if idempotency_key is not None:
            rpc_params["idempotency_key"] = idempotency_key
        raw = await self._runtime._rpc("meta/run_flow", rpc_params)
        run_id = raw.get("run_id") if isinstance(raw, dict) else None
        if not isinstance(run_id, str):
            raise RuntimeError(f"unexpected run_flow response: {raw!r}")
        if requested is not None:
            echoed = raw.get("role_targets")
            if not _role_targets_echoed(requested, echoed):
                cancel_error: BaseException | None = None
                try:
                    await self.cancel_flow(run_id)
                except Exception as error:  # reported on the raised error
                    cancel_error = error
                raise FlowRoleTargetsNotAppliedError(
                    f"meta/run_flow started run {run_id} without echoing its role_targets; "
                    + (
                        "the run was canceled"
                        if cancel_error is None
                        else f"canceling it failed: {cancel_error}"
                    ),
                    run_id=run_id,
                    requested=requested,
                    echoed=echoed,
                    cancel_error=cancel_error,
                )
        return run_id

    # -----------------------------------------------------------------
    # Mob/run labels — meta-side sidecar metadata
    # -----------------------------------------------------------------

    async def set_mob_labels(self, labels: dict[str, str]) -> None:
        """Replace the label set associated with this mob.

        Meta owns these labels — they are not part of meerkat-mob.
        Replacement is wholesale; existing labels not present in
        ``labels`` are dropped. Pass ``{}`` to clear.
        """
        await self._runtime._rpc("meta/mob_labels/set", {"labels": dict(labels)})

    async def get_mob_labels(self) -> dict[str, str]:
        """Return the label set associated with this mob (or ``{}``)."""
        raw = await self._runtime._rpc("meta/mob_labels/get")
        if isinstance(raw, dict):
            labels = raw.get("labels", {})
            if isinstance(labels, dict):
                return {str(k): str(v) for k, v in labels.items()}
        return {}

    async def delete_mob_labels(self) -> None:
        """Remove the label set associated with this mob."""
        await self._runtime._rpc("meta/mob_labels/delete")

    async def set_run_labels(self, run_id: str, labels: dict[str, str]) -> None:
        """Replace the label set associated with ``run_id`` under this mob.

        Replacement is wholesale (see :meth:`set_mob_labels`).
        """
        await self._runtime._rpc(
            "meta/run_labels/set", {"run_id": run_id, "labels": dict(labels)}
        )

    async def get_run_labels(self, run_id: str) -> dict[str, str]:
        """Return the label set for ``run_id`` (or ``{}``)."""
        raw = await self._runtime._rpc("meta/run_labels/get", {"run_id": run_id})
        if isinstance(raw, dict):
            labels = raw.get("labels", {})
            if isinstance(labels, dict):
                return {str(k): str(v) for k, v in labels.items()}
        return {}

    async def delete_run_labels(self, run_id: str) -> None:
        """Remove the label set for ``run_id``."""
        await self._runtime._rpc("meta/run_labels/delete", {"run_id": run_id})

    # -----------------------------------------------------------------
    # Member hosts: bind, list and revoke on the running mob
    # -----------------------------------------------------------------

    def _host_answer_transport_timeout(self, floor: float) -> float:
        """How long the transport waits for the answer of a bind or a
        revoke: its own request timeout, and never less than ``floor``, the
        time the gateway may wait for the member host and a margin."""
        configured = getattr(self._runtime._transport, "request_timeout", None)
        if (
            isinstance(configured, (int, float))
            and not isinstance(configured, bool)
            and configured > floor
        ):
            return float(configured)
        return floor

    async def hosts(self) -> list[MobHostStatus]:
        """List the member hosts this mob tracks (``meta/mob_hosts/list``).

        One :class:`MobHostStatus` for each host a bind was started for: a
        bound host with its endpoint, authority epoch and declared
        capabilities, and a host whose bind is open, was refused or is
        unfinished (``bind_phase == "requested"``) with none of them. The
        read asks no host anything, changes nothing, and is served by a
        candidate launch. A mob no host was bound to answers an empty list.
        """
        raw = await self._runtime._rpc("meta/mob_hosts/list", {})
        return mob_hosts_from_dict(raw)

    async def bind_host(self, descriptor: Mapping[str, Any]) -> MobBindHostResult:
        """Bind a member host to this running mob (``meta/mob_hosts/bind``).

        ``descriptor`` is the binding descriptor the member host wrote when
        it started (``rkat mob host --descriptor-out``), as the object its
        JSON holds: ``kind`` (``"host"``), ``address``, ``identity``,
        ``bootstrap_token`` and, for a host that serves live channels,
        ``live_endpoint``. The mob and its members are left as they are:
        nothing is stopped, recreated or built again. The answer's
        ``host_id`` is the ``placement`` of an agent to be placed on the
        host, and what :meth:`revoke_host` takes.

        The descriptor holds the host's one-time bootstrap token. It is
        sent once, in this request, and nothing of it is kept: no
        attribute, no cache, no log record. Read it from the host's file
        when you call this and do not store it elsewhere.

        The call reaches what the gateway's own connection may do and no
        more. What the mob answers is raised as the
        :class:`~meerkat_meta.errors.RpcError` the gateway answered, with
        the mob's code, data and message. A candidate launch refuses every
        bind (``-32047``, ``kind`` ``candidate_launch``).

        A refusal binds nothing, and the mob keeps running. ``-32026`` with
        ``data == {"host": host_id}``: the bind made no connection to the
        descriptor's address and nothing was sent. ``-32602`` with no data:
        the host rejected it (a token that is not the host's or that an
        earlier bind used, or a host another mob of the same id holds).
        ``-32028``: the host has since ended the binding the mob's entry was
        made against. After each the host is listed as ``requested``, and
        :meth:`revoke_host` clears it. The host writes a new descriptor once
        a bind has used its token, so read the file again for a bind after
        a revoke. Binding a host that is already bound to this mob answers
        the same binding.

        An outcome that is not known is not a refusal: when the host's
        address took the bind and no usable answer came, this raises
        :class:`~meerkat_meta.errors.MobHostOutcomeUncertainError`, the
        mob's actor has stopped, and the gateway has to be started again
        before the mob takes any work. A bind of the same host at the same
        address then settles it.

        The gateway waits for the member host before it answers, so the
        transport waits at least 90 seconds for this answer. A caller
        whose wait ends first reads :meth:`hosts` to learn what the mob
        holds.
        """
        if not isinstance(descriptor, Mapping):
            # Nothing of the argument is quoted: a caller may have passed
            # the descriptor's text, which holds the token.
            raise TypeError(
                "descriptor must be the object of a member host's binding descriptor "
                "(parse the file's JSON first)"
            )
        raw = await self._runtime._rpc(
            "meta/mob_hosts/bind",
            {"descriptor": dict(descriptor)},
            transport_timeout=self._host_answer_transport_timeout(
                _MOB_HOST_BIND_TRANSPORT_FLOOR_SECONDS
            ),
        )
        return MobBindHostResult.from_dict(raw)

    async def revoke_host(self, host_id: str) -> MobRevokeHostResult:
        """Revoke a member host of this running mob
        (``meta/mob_hosts/revoke``).

        ``host_id`` is the host's id, as :meth:`bind_host` and
        :meth:`hosts` answer it. A bound host is told first and ends the
        members the mob placed on it; the answer names them
        (``released_members``). Their placement stays recorded: the mob
        does not move them to another host. A host that is only
        ``requested`` is cleared without a word to any host. The mob's
        other members are left as they are.

        A candidate launch refuses every revoke (``-32047``, ``kind``
        ``candidate_launch``), and what the mob answers is raised as the
        :class:`~meerkat_meta.errors.RpcError` the gateway answered.

        A bound host that is down cannot be revoked: the mob ends a binding
        only with the host's answer. The revoke is refused ``-32026`` with
        ``data == {"host": host_id}``, nothing was sent, the host stays
        ``bound`` and the mob keeps running. The revoke is then owed: a bind
        of that host is refused until it has gone through. Call this again
        once the host serves at its address again. A gateway that is started
        again sends the owed revoke itself, and tries again while nothing
        takes a connection at the host's address: started while the host is
        down, it still lists the host as bound, and the revoke is still
        owed.

        When the host's address took the revoke and no usable answer came,
        the outcome is not known and this raises
        :class:`~meerkat_meta.errors.MobHostOutcomeUncertainError`: the
        mob's actor has stopped. The gateway that is started again sends
        the revoke again itself, and the mob runs once the host answers it
        or nothing listens at the host's address. While the host takes
        connections and does not answer, the mob does not run.

        The gateway waits for a bound host to end its members before it
        answers, so the transport waits at least 150 seconds for this
        answer. A caller whose wait ends first reads :meth:`hosts` to
        learn whether the mob still tracks the host.
        """
        if not isinstance(host_id, str) or host_id == "":
            raise TypeError("host_id must be a non-empty string: a host's id")
        raw = await self._runtime._rpc(
            "meta/mob_hosts/revoke",
            {"host_id": host_id},
            transport_timeout=self._host_answer_transport_timeout(
                _MOB_HOST_REVOKE_TRANSPORT_FLOOR_SECONDS
            ),
        )
        return MobRevokeHostResult.from_dict(raw)

    # -----------------------------------------------------------------
    # Batch
    # -----------------------------------------------------------------

    async def collect_completed(self) -> list[tuple[str, RichMemberSnapshot]]:
        """Collect all members that have reached a final state."""
        from .types import RichMemberSnapshot
        raw = await self._runtime._rpc("meta/collect_completed")
        results: list[tuple[str, RichMemberSnapshot]] = []
        entries = raw.get("completed", []) if isinstance(raw, dict) else raw if isinstance(raw, list) else []
        for entry in entries:
            member_id = entry.get("member_id", "")
            snapshot = RichMemberSnapshot.from_dict(entry.get("snapshot", entry))
            results.append((member_id, snapshot))
        return results

    # -----------------------------------------------------------------
    # Server-side readiness
    # -----------------------------------------------------------------

    async def wait_ready(
        self,
        *,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        """Wait until all current mob members are startup-ready for orchestration.

        Relays meerkat 0.6's ``MobHandle::wait_for_ready``. Returns a dict
        ``{"ready": [{"agent_identity", "snapshot"}], "timeout": bool}``.
        ``timeout=True`` means partial readiness within the deadline; the
        ``ready`` list will be empty in that case.

        :param timeout: optional seconds to wait. Omit/``None`` waits up to a
            generous server-side default ceiling (~10 minutes); pass an explicit
            value to override. The wait returns as soon as members converge — the
            ceiling is only the wall before ``timeout=True`` is reported.
        """
        params: dict[str, Any] = {}
        if timeout is not None:
            params["timeout_ms"] = int(timeout * 1000)
        raw = await self._runtime._rpc("meta/wait_ready", params)
        if not isinstance(raw, dict):
            return {"ready": [], "timeout": False}
        return {
            "ready": list(raw.get("ready", [])),
            "timeout": bool(raw.get("timeout", False)),
        }

    # -----------------------------------------------------------------
    # Polling helpers (client-side)
    # -----------------------------------------------------------------

    async def wait_one(
        self,
        member_id: str,
        *,
        poll_interval: float = 1.0,
        timeout: float | None = None,
    ) -> RichMemberSnapshot:
        """Poll member_status until the member reaches a final state.

        Raises ``TimeoutError`` if *timeout* seconds elapse before completion.
        """
        import asyncio
        import time

        from .types import RichMemberSnapshot

        deadline = time.monotonic() + timeout if timeout is not None else None
        while True:
            snapshot = await self.member_status(member_id)
            if snapshot.is_final:
                return snapshot
            if deadline is not None and time.monotonic() >= deadline:
                raise TimeoutError(
                    f"member {member_id!r} did not reach final state "
                    f"within {timeout}s"
                )
            await asyncio.sleep(poll_interval)

    async def wait_all(
        self,
        member_ids: list[str],
        *,
        poll_interval: float = 1.0,
        timeout: float | None = None,
    ) -> list[RichMemberSnapshot]:
        """Wait for all listed members to reach final state.

        Polls in parallel via ``asyncio.gather``. Raises ``TimeoutError``
        if *timeout* seconds elapse before all members complete.
        """
        import asyncio

        from .types import RichMemberSnapshot

        tasks = [
            self.wait_one(mid, poll_interval=poll_interval, timeout=timeout)
            for mid in member_ids
        ]
        return list(await asyncio.gather(*tasks))

    # Alias for backward compatibility
    send_message = send

    # -- The identity-first calls, for this handle's mob --------------------
    #
    # The runtime's calls by identity (``runtime.send``, ``dispatch``,
    # ``grant_tool``, ...) address the mob the launch names. A handle offers
    # the same calls for its own mob, under the runtime's names. Three of
    # those names the handle has already for its mob-member calls
    # (``send``, ``status``, ``reconcile``), so the runtime's three are here
    # as ``send_identity``, ``status_identity`` and ``reconcile_identity``.
    # ``realm_mcp_*`` and ``list_identities`` are the host's and stay on the
    # runtime.

    def agent(self, identity: str) -> IdentityAgentHandle:
        """An identity-scoped agent handle for an identity of this handle's
        mob: :meth:`MetaRuntime.agent`. Its ``send``, ``dispatch``, ``status``
        and waits are the identity-first ones."""
        return IdentityAgentHandle(self._runtime, identity)

    @property
    def identities(self) -> IdentitiesHandle:
        """Long-term agents of this handle's mob (``meta/identity/*``):
        :attr:`MetaRuntime.identities`."""
        return IdentitiesHandle(self._runtime)

    async def send_status(self, identity: str, session_id: str, input_id: str) -> Any:
        """:meth:`MetaRuntime.send_status` for this handle's mob."""
        return await self._runtime.send_status(identity, session_id, input_id)

    async def input_facts(self, identity: str, session_id: str, input_id: str) -> Any:
        """:meth:`MetaRuntime.input_facts` for this handle's mob."""
        return await self._runtime.input_facts(identity, session_id, input_id)

    async def dispatch(
        self,
        identity: str,
        dispatch_input: Any,
        *,
        track_turn: bool = False,
        expected_scope: Any = None,
    ) -> Any:
        """:meth:`MetaRuntime.dispatch` for this handle's mob."""
        return await self._runtime.dispatch(
            identity,
            dispatch_input,
            track_turn=track_turn,
            expected_scope=expected_scope,
        )

    async def dispatch_text(
        self,
        identity: str,
        text: str,
        *,
        origin: str = "system",
        correlation_id: str | None = None,
        idempotency_key: str | None = None,
        track_turn: bool = False,
        expected_scope: Any = None,
    ) -> Any:
        """:meth:`MetaRuntime.dispatch_text` for this handle's mob."""
        return await self._runtime.dispatch_text(
            identity,
            text,
            origin=origin,
            correlation_id=correlation_id,
            idempotency_key=idempotency_key,
            track_turn=track_turn,
            expected_scope=expected_scope,
        )

    async def recover_delivery(
        self,
        identity: str,
        scope: Any,
        *,
        idempotency_key: str,
        correlation_id: str,
        timeout: float | None = None,
    ) -> Any:
        """:meth:`MetaRuntime.recover_delivery` for this handle's mob."""
        return await self._runtime.recover_delivery(
            identity,
            scope,
            idempotency_key=idempotency_key,
            correlation_id=correlation_id,
            timeout=timeout,
        )

    async def turn_result(self, identity: str, ticket: str) -> Any:
        """:meth:`MetaRuntime.turn_result` for this handle's mob."""
        return await self._runtime.turn_result(identity, ticket)

    async def subscribe(self, identity: str) -> Any:
        """:meth:`MetaRuntime.subscribe` for this handle's mob."""
        return await self._runtime.subscribe(identity)

    async def registered_spec(self, identity: str) -> RegisteredSpec:
        """:meth:`MetaRuntime.registered_spec` for this handle's mob."""
        return await self._runtime.registered_spec(identity)

    async def inspect_identity(self, identity: str) -> Any:
        """:meth:`MetaRuntime.inspect_identity` for this handle's mob."""
        return await self._runtime.inspect_identity(identity)

    async def completion_cursor(self, identity: str) -> CompletionCursor | None:
        """:meth:`MetaRuntime.completion_cursor` for this handle's mob."""
        return await self._runtime.completion_cursor(identity)

    async def respawn(self, identity: str) -> Any:
        """:meth:`MetaRuntime.respawn` for this handle's mob."""
        return await self._runtime.respawn(identity)

    async def retire(self, identity: str) -> Any:
        """:meth:`MetaRuntime.retire` for this handle's mob."""
        return await self._runtime.retire(identity)

    async def reset(self, identity: str) -> Any:
        """:meth:`MetaRuntime.reset` for this handle's mob."""
        return await self._runtime.reset(identity)

    async def delete_identity(self, identity: str) -> Any:
        """:meth:`MetaRuntime.delete_identity` for this handle's mob."""
        return await self._runtime.delete_identity(identity)

    async def compact_member(
        self,
        identity: str,
        *,
        floor_tokens: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.compact_member` for this handle's mob."""
        return await self._runtime.compact_member(
            identity, floor_tokens=floor_tokens, timeout=timeout
        )

    async def wait_until_ready(
        self,
        identities: list[str],
        *,
        timeout: float = 60,
        poll_interval: float = 1.5,
    ) -> None:
        """:meth:`MetaRuntime.wait_until_ready` for this handle's mob."""
        return await self._runtime.wait_until_ready(
            identities,
            timeout=timeout,
            poll_interval=poll_interval,
        )

    async def identity_bootstrap_status(self) -> IdentityBootstrapStatus:
        """:meth:`MetaRuntime.identity_bootstrap_status` for this handle's mob."""
        return await self._runtime.identity_bootstrap_status()

    async def wait_identity_bootstrap(
        self,
        *,
        timeout: float | None = None,
        target: str = "materialized",
    ) -> IdentityBootstrapStatus:
        """:meth:`MetaRuntime.wait_identity_bootstrap` for this handle's mob."""
        return await self._runtime.wait_identity_bootstrap(timeout=timeout, target=target)

    async def activate_member_instruction(
        self,
        identity: str,
        activation: dict[str, Any],
        *,
        transport_timeout: float | None = None,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.activate_member_instruction` for this handle's mob."""
        return await self._runtime.activate_member_instruction(
            identity,
            activation,
            transport_timeout=transport_timeout,
        )

    async def member_instruction_activations(
        self,
        identity: str,
        *,
        namespace: str | None = None,
        key: str | None = None,
        offset: int | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.member_instruction_activations` for this handle's mob."""
        return await self._runtime.member_instruction_activations(
            identity,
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
        target: dict[str, Any],
        *,
        content_sha256: str | None = None,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.set_instruction` for this handle's mob."""
        return await self._runtime.set_instruction(
            namespace,
            key,
            revision,
            body,
            target,
            content_sha256=content_sha256,
        )

    async def revoke_instruction(
        self,
        namespace: str,
        key: str,
        revision: int,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.revoke_instruction` for this handle's mob."""
        return await self._runtime.revoke_instruction(namespace, key, revision)

    async def instruction_status(
        self,
        *,
        namespace: str | None = None,
        key: str | None = None,
        identity: str | None = None,
        profile: str | None = None,
        offset: int | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.instruction_status` for this handle's mob."""
        return await self._runtime.instruction_status(
            namespace=namespace,
            key=key,
            identity=identity,
            profile=profile,
            offset=offset,
            limit=limit,
        )

    async def prune_member_system_rows(
        self,
        identity: str,
        remove: list[dict[str, Any]],
        *,
        retire_superseded_activation_bodies: bool = False,
        expected_parent_revision: str | None = None,
        note: str | None = None,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.prune_member_system_rows` for this handle's mob."""
        return await self._runtime.prune_member_system_rows(
            identity,
            remove,
            retire_superseded_activation_bodies=retire_superseded_activation_bodies,
            expected_parent_revision=expected_parent_revision,
            note=note,
        )

    async def grant_tool(
        self,
        identity: str,
        *,
        tool: str | None = None,
        family: str | None = None,
        duration_ms: int | None = None,
        expires_at_ms: int | None = None,
        reason: str | None = None,
        decision_ref: str | None = None,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.grant_tool` for this handle's mob."""
        return await self._runtime.grant_tool(
            identity,
            tool=tool,
            family=family,
            duration_ms=duration_ms,
            expires_at_ms=expires_at_ms,
            reason=reason,
            decision_ref=decision_ref,
        )

    async def revoke_tool_grant(
        self, grant_id: str, *, reason: str | None = None
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.revoke_tool_grant` for this handle's mob."""
        return await self._runtime.revoke_tool_grant(grant_id, reason=reason)

    async def list_tool_grants(
        self, identity: str, *, include_ended: bool = False
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.list_tool_grants` for this handle's mob."""
        return await self._runtime.list_tool_grants(identity, include_ended=include_ended)

    async def tool_grant_audit(
        self,
        identity: str,
        *,
        after_sequence: int | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """:meth:`MetaRuntime.tool_grant_audit` for this handle's mob."""
        return await self._runtime.tool_grant_audit(
            identity,
            after_sequence=after_sequence,
            limit=limit,
        )

    async def send_identity(
        self,
        identity: str,
        content: "str | list",
        *,
        track_turn: bool = False,
        expected_spec_digest: str | None = None,
        idempotency_key: str | None = None,
        handling_mode: str | None = None,
        notice: str | None = None,
    ) -> Any:
        """Send to an identity of this handle's mob: :meth:`MetaRuntime.send`
        (``meta/send``).

        The handle's own :meth:`send` is the mob-member send
        (``meta/send_message``), so the runtime's call has this name here.
        """
        if notice is None:
            return await self._runtime.send(
                identity,
                content,
                track_turn=track_turn,
                expected_spec_digest=expected_spec_digest,
                idempotency_key=idempotency_key,
                handling_mode=handling_mode,
            )
        return await self._runtime.send(
            identity,
            content,
            track_turn=track_turn,
            expected_spec_digest=expected_spec_digest,
            idempotency_key=idempotency_key,
            handling_mode=handling_mode,
            notice=notice,
        )

    async def status_identity(self, identity: str) -> Any:
        """The status of an identity of this handle's mob:
        :meth:`MetaRuntime.status` (``meta/status_identity``).

        The handle's own :meth:`status` is the runtime status
        (``meta/status``), so the runtime's call has this name here.
        """
        return await self._runtime.status(identity)

    async def reconcile_identity(self) -> Any:
        """Reconcile the identities of this handle's mob:
        :meth:`MetaRuntime.reconcile` (``meta/reconcile_identity``).

        The handle's own :meth:`reconcile` reconciles modules
        (``meta/reconcile``), so the runtime's call has this name here.
        """
        return await self._runtime.reconcile()

    async def subscribe_agent(self, member_id: str) -> AsyncIterator[AgentEvent]:
        """Stream events for one agent. Pure observation."""
        bridge = self._runtime.sse_bridge()
        async for event in bridge.agent_events(member_id):
            yield AgentEvent.from_sse(event, agent_id=member_id)

    async def subscribe_mob(self) -> AsyncIterator[MobEvent]:
        """Stream mob-wide events. Pure observation."""
        bridge = self._runtime.sse_bridge()
        async for event in bridge.mob_events():
            yield MobEvent.from_sse(event)


class ToolCaller:
    """Bound callable scoped to one MCP module.

    Wraps ``MobHandle.call_tool`` with a fixed ``module_id`` and unwraps
    the result so callers get raw data instead of ``CallToolResult``.
    """

    def __init__(self, mob_handle: MobHandle, module_id: str) -> None:
        self._mob_handle = mob_handle
        self._module_id = module_id

    async def __call__(self, tool: str, **kwargs: Any) -> Any:
        """Call a tool on the bound MCP module, return unwrapped result.

        Raises whatever ``call_tool`` raises on failure (e.g. ``RpcError``).
        """
        result = await self._mob_handle.call_tool(self._module_id, tool, kwargs or None)
        return result.result


class SseBridge:
    """Bridge for streaming SSE from the Rust backend's HTTP server.

    With ``mob_id`` the two streams are the named mob's: their URLs carry
    ``?mob_id=``, after the gateway's ``mob_addressing`` capability was read.
    """

    def __init__(self, runtime: MetaRuntime, mob_id: str | None = None):
        self._runtime = runtime
        self._mob_id = mob_id

    async def _mob_query(self, route: str) -> str:
        if self._mob_id is None:
            return ""
        await self._runtime._require_feature(
            MOB_ADDRESSING, method=route, without=_WITHOUT_MOB_ADDRESSING
        )
        return "?mob_id=" + url_quote(self._mob_id, safe="")

    def _base_url(self) -> str:
        base = self._runtime.rust_http_base_url
        if base is None:
            raise NotConnectedError(
                "SSE bridge requires rust_http_base_url — set it via "
                "runtime.set_rust_http_base('http://127.0.0.1:8081') or "
                "ensure the Rust binary reports it during bootstrap"
            )
        return base

    async def agent_events(self, agent_id: str) -> AsyncIterator[SseEvent]:
        url = f"{self._base_url()}/agents/{agent_id}/events"
        url += await self._mob_query("GET /agents/{agent_id}/events")
        async for event in self._stream_sse(url):
            yield event

    async def mob_events(self) -> AsyncIterator[SseEvent]:
        url = f"{self._base_url()}/mob/events"
        url += await self._mob_query("GET /mob/events")
        async for event in self._stream_sse(url):
            yield event

    async def _stream_sse(
        self,
        url: str,
        *,
        method: str = "GET",
        body: bytes | None = None,
    ) -> AsyncIterator[SseEvent]:
        async def _read_chunks() -> AsyncIterator[bytes]:
            req = urllib_request.Request(url, method=method, data=body)
            req.add_header("Accept", "text/event-stream")
            if body is not None:
                req.add_header("Content-Type", "application/json")
            response = await asyncio.to_thread(urllib_request.urlopen, req)
            try:
                while True:
                    # read1 returns the bytes that have arrived (at most
                    # 4096) and blocks only while there are none. read(4096)
                    # waits until 4096 bytes have accumulated, which holds
                    # back every event of a short run, and the last events of
                    # a longer one, until later activity fills the buffer.
                    # At the end of the stream both return b"".
                    chunk = await asyncio.to_thread(response.read1, 4096)
                    if not chunk:
                        break
                    yield chunk
            finally:
                response.close()

        async for event in parse_sse_stream(_read_chunks()):
            yield event


class AsgiApp:
    """ASGI app: REST handled directly, SSE proxied to Rust backend."""

    def __init__(
        self,
        runtime: MetaRuntime,
        console: bool = True,
        auth_config: Any | None = None,
        fallback_app: Any | None = None,
    ):
        if auth_config is not None:
            config_dict = _auth_config_to_dict(auth_config)
            if config_dict.get("provider") == "google":
                raise ValueError(
                    "GoogleAuthConfig cannot be used with the Python ASGI facade — "
                    "asymmetric OIDC/JWKS verification requires the Rust gateway. "
                    "Use auth=auth.jwt(...) for direct ASGI deployments, or route "
                    "through the Rust gateway for Google auth."
                )
        self._runtime = runtime
        self._console = console
        self._auth_config = auth_config
        self._fallback_app = self._normalize_fallback(fallback_app)

    @staticmethod
    def _normalize_fallback(app: Any) -> Any:
        if app is None:
            return None
        if callable(app):
            return app
        if isinstance(app, list):
            try:
                from starlette.applications import Starlette
            except ImportError:
                raise ImportError(
                    "extra_routes is a list of Route objects but starlette is not installed. "
                    "Install starlette or pass an ASGI app directly."
                )
            return Starlette(routes=app)
        return app

    async def __call__(self, scope: dict[str, Any], receive: Any, send: Any) -> None:
        if scope["type"] != "http":
            if self._fallback_app is not None:
                await self._fallback_app(scope, receive, send)
            return

        path: str = scope.get("path", "/")
        method: str = scope.get("method", "GET")

        if path == "/healthz":
            await _send_response(send, 200, b"ok", content_type=b"text/plain")
            return

        # Gate console/observation routes when console=False.
        if not self._console:
            is_console_route = (
                path.startswith("/console")
                or path == "/mob/events"
                or (path.startswith("/agents/") and path.endswith("/events"))
            )
            if is_console_route:
                await _send_response(send, 404, b'{"error":"not found"}')
                return

        # Enforce auth when auth_config is provided.
        if self._auth_config is not None and path != "/healthz":
            headers = dict(scope.get("headers", []))
            auth_header = headers.get(
                b"authorization", b""
            ).decode("utf-8", errors="replace")
            if not auth_header.startswith("Bearer ") or not auth_header[7:].strip():
                resp = json.dumps({"error": "unauthorized"}).encode()
                await _send_response(send, 401, resp)
                return
            token = auth_header[7:].strip()
            if not _validate_bearer_token(token, self._auth_config):
                resp = json.dumps({"error": "unauthorized", "reason": "invalid_token"}).encode()
                await _send_response(send, 401, resp)
                return

        if path == "/rpc" and method == "POST":
            body = await _read_body(receive)
            request_id = None
            try:
                parsed = json.loads(body)
            except (json.JSONDecodeError, ValueError) as exc:
                resp = json.dumps({
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": -32700, "message": f"Parse error: {exc}"},
                }).encode()
                await _send_response(send, 200, resp)
                return
            if not isinstance(parsed, dict) or "method" not in parsed:
                resp = json.dumps({
                    "jsonrpc": "2.0",
                    "id": parsed.get("id") if isinstance(parsed, dict) else None,
                    "error": {"code": -32600, "message": "Invalid Request: must be a JSON object with a method field"},
                }).encode()
                await _send_response(send, 200, resp)
                return
            request_id = parsed.get("id")
            try:
                result = await self._runtime._rpc(
                    parsed.get("method", ""),
                    parsed.get("params"),
                )
                resp = json.dumps({
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "result": result,
                }).encode()
                await _send_response(send, 200, resp)
            except RpcError as exc:
                # Pre-fix this used `exc.message`, an attribute that
                # never existed on `RpcError`. The handler then fell
                # through to the generic `except Exception` arm and
                # returned -32603 with an `AttributeError` message,
                # masking the real RPC code/message.
                error_payload: dict[str, Any] = {"code": exc.code, "message": str(exc)}
                if exc.data is not None:
                    error_payload["data"] = exc.data
                resp = json.dumps({
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "error": error_payload,
                }).encode()
                await _send_response(send, 200, resp)
            except Exception as exc:
                resp = json.dumps({
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "error": {"code": -32603, "message": str(exc)},
                }).encode()
                await _send_response(send, 200, resp)
            return

        if path.startswith("/agents/") and path.endswith("/events") and method == "GET":
            parts = path.split("/")
            if len(parts) >= 4:
                agent_id = parts[2]
                bridge = self._runtime.sse_bridge()
                await self._proxy_sse(send, bridge.agent_events(agent_id))
                return

        if path == "/mob/events" and method == "GET":
            bridge = self._runtime.sse_bridge()
            await self._proxy_sse(send, bridge.mob_events())
            return

        if self._fallback_app is not None:
            await self._fallback_app(scope, receive, send)
            return

        await _send_response(send, 404, b'{"error":"not found"}')

    async def _proxy_sse(
        self,
        send: Any,
        event_stream: AsyncIterator[SseEvent],
    ) -> None:
        try:
            first_event: SseEvent | None = None
            async for event in event_stream:
                first_event = event
                break

            if first_event is None:
                await _send_response(send, 204, b"")
                return
        except Exception as exc:
            err = json.dumps({"error": f"SSE backend unavailable: {exc}"}).encode()
            await _send_response(send, 502, err)
            return

        await send({
            "type": "http.response.start",
            "status": 200,
            "headers": [
                [b"content-type", b"text/event-stream"],
                [b"cache-control", b"no-cache"],
                [b"connection", b"keep-alive"],
            ],
        })

        await send({
            "type": "http.response.body",
            "body": first_event.encode().encode("utf-8"),
            "more_body": True,
        })

        try:
            async for event in event_stream:
                chunk = event.encode().encode("utf-8")
                await send({"type": "http.response.body", "body": chunk, "more_body": True})
        except Exception:
            pass
        await send({"type": "http.response.body", "body": b""})


def _serialize_config(config: Any, _seen: set[int] | None = None) -> Any:
    """Serialize a config object to a JSON-compatible dict.

    Calls to_dict() on dataclass configs (GoogleAuthConfig, JwtAuthConfig,
    etc.) so json.dumps won't fail with TypeError during meta/init.
    Non-serializable leaves (e.g. storage backend instances) are converted
    to their qualified class name so the gateway receives a meaningful
    string instead of crashing the transport.  Cycle-safe via id-set.
    """
    if config is None or isinstance(config, (bool, int, float, str)):
        return config
    obj_id = id(config)
    if _seen is None:
        _seen = set()
    if obj_id in _seen:
        return f"[circular:{type(config).__qualname__}]"
    _seen.add(obj_id)
    if hasattr(config, "to_dict"):
        return config.to_dict()
    if isinstance(config, dict):
        return {k: _serialize_config(v, _seen) for k, v in config.items()}
    if isinstance(config, (list, tuple)):
        return [_serialize_config(v, _seen) for v in config]
    # Non-serializable object — use qualified class name so the gateway
    # gets a meaningful identifier instead of a TypeError.
    return f"{type(config).__module__}.{type(config).__qualname__}"


def _auth_config_to_dict(auth_config: Any) -> dict[str, Any]:
    """Normalize an auth config to a plain dict.

    Accepts JwtAuthConfig/GoogleAuthConfig (with to_dict()), plain dicts,
    or anything else (returns empty dict for fail-closed behavior).
    """
    if hasattr(auth_config, "to_dict"):
        return auth_config.to_dict()
    if isinstance(auth_config, dict):
        return auth_config
    return {}


def _validate_bearer_token(token: str, auth_config: Any) -> bool:
    """Validate a bearer token against the auth config.

    For JwtAuthConfig / {"provider": "jwt"} (shared-secret HMAC): full
    signature verification plus iss, aud, exp, and nbf claim checks
    with leeway.

    Google and unknown providers are rejected (fail closed). Google auth
    is blocked at AsgiApp construction time, but this is a defense-in-depth
    fallback.
    """
    config_dict = _auth_config_to_dict(auth_config)
    provider = config_dict.get("provider", "")

    if provider != "jwt":
        return False

    parts = token.split(".")
    if len(parts) != 3:
        return False

    try:
        header_b64 = parts[0] + "=" * (-len(parts[0]) % 4)
        header = json.loads(base64.urlsafe_b64decode(header_b64))
    except Exception:
        return False

    # Header must be a dict with alg field.
    if not isinstance(header, dict):
        return False

    secret = config_dict.get("shared_secret", "")
    if not secret:
        return False
    if header.get("alg") != "HS256":
        return False

    # Verify HMAC-SHA256 signature
    signing_input = f"{parts[0]}.{parts[1]}".encode("utf-8")
    expected_sig = base64.urlsafe_b64encode(
        hmac.new(secret.encode("utf-8"), signing_input, hashlib.sha256).digest()
    ).rstrip(b"=").decode("utf-8")
    if not hmac.compare_digest(expected_sig, parts[2]):
        return False

    # Decode and validate claims — must be a JSON object.
    try:
        payload_b64 = parts[1] + "=" * (-len(parts[1]) % 4)
        claims = json.loads(base64.urlsafe_b64decode(payload_b64))
    except Exception:
        return False

    if not isinstance(claims, dict):
        return False

    if config_dict.get("issuer") and claims.get("iss") != config_dict["issuer"]:
        return False
    expected_aud = config_dict.get("audience")
    if expected_aud:
        token_aud = claims.get("aud")
        # JWT aud may be a string or an array of strings (RFC 7519 §4.1.3).
        if isinstance(token_aud, list):
            if expected_aud not in token_aud:
                return False
        elif token_aud != expected_aud:
            return False

    # Enforce expiry with leeway — exp/nbf must be numeric.
    leeway = config_dict.get("leeway_seconds", 60)
    now = time.time()
    exp = claims.get("exp")
    if exp is not None:
        if not isinstance(exp, (int, float)):
            return False
        if now > exp + leeway:
            return False
    nbf = claims.get("nbf")
    if nbf is not None:
        if not isinstance(nbf, (int, float)):
            return False
        if now < nbf - leeway:
            return False

    return True


async def _read_body(receive: Any) -> bytes:
    body = b""
    while True:
        message = await receive()
        body += message.get("body", b"")
        if not message.get("more_body", False):
            break
    return body


async def _send_response(
    send: Any,
    status: int,
    body: bytes,
    content_type: bytes = b"application/json",
) -> None:
    await send({
        "type": "http.response.start",
        "status": status,
        "headers": [[b"content-type", content_type]],
    })
    await send({"type": "http.response.body", "body": body})
