"""Public domain types for the Meerkat Python SDK.

These are the types returned by :class:`~meerkat.Session` and
:class:`~meerkat.MeerkatClient` methods.  They replace the ``Wire*``
prefixed generated types which are now an internal implementation detail.
"""

from __future__ import annotations

import sys
from dataclasses import dataclass, field
from typing import Any, Literal, NewType, Union

# Python 3.10 has no typing.NotRequired, and its TypedDict ignores it.
if sys.version_info >= (3, 11):
    from typing import NotRequired, TypedDict
else:
    from typing_extensions import NotRequired, TypedDict

from .generated import types as _wire_types
from .generated.types import CONTRACT_VERSION as CONTRACT_VERSION  # re-export
from .reasoning_effort import ReasoningEffortReport
from .generated.types import (
    AttentionBindingRequest as AttentionBindingRequest,
    AttentionBindingResult as AttentionBindingResult,
    AttentionDelegatedAuthority as AttentionDelegatedAuthority,
    AttentionListRequest as AttentionListRequest,
    AttentionListResult as AttentionListResult,
    AttentionProjectionPolicy as AttentionProjectionPolicy,
    BridgeBootstrapToken as BridgeBootstrapToken,
    BridgeCommandCancelTrackedMemberInput as BridgeCommandCancelTrackedMemberInput,
    BridgeCommandObserveSupervisorRotation as BridgeCommandObserveSupervisorRotation,
    BridgeHostCapabilityRequirements as BridgeHostCapabilityRequirements,
    BridgeLiveControlOutcome as BridgeLiveControlOutcome,
    BridgeLiveControlOutcomeCommitInput as BridgeLiveControlOutcomeCommitInput,
    BridgeLiveControlOutcomeInterrupt as BridgeLiveControlOutcomeInterrupt,
    BridgeLiveControlOutcomeRefresh as BridgeLiveControlOutcomeRefresh,
    BridgeLiveControlOutcomeTruncate as BridgeLiveControlOutcomeTruncate,
    BridgeLiveControlVerb as BridgeLiveControlVerb,
    BridgeLiveControlVerbCommitInput as BridgeLiveControlVerbCommitInput,
    BridgeLiveControlVerbInterrupt as BridgeLiveControlVerbInterrupt,
    BridgeLiveControlVerbRefresh as BridgeLiveControlVerbRefresh,
    BridgeLiveControlVerbTruncate as BridgeLiveControlVerbTruncate,
    BridgeTrackedInputCancelOutcome as BridgeTrackedInputCancelOutcome,
    BridgeTurnOutcomeRecord as BridgeTurnOutcomeRecord,
    CommsSendResult as CommsSendResult,
    PeerDeliveryOutcome as PeerDeliveryOutcome,
    PeerDeliveryOutcomeDurablyResolved as PeerDeliveryOutcomeDurablyResolved,
    PeerDeliveryOutcomeDurablyResolvedPayload as PeerDeliveryOutcomeDurablyResolvedPayload,
    PeerIngressTerminalOutcomeKind as PeerIngressTerminalOutcomeKind,
    AdmissionDropReason as AdmissionDropReason,
    CommsPeerUnreachableReason as CommsPeerUnreachableReason,
    CommsSendErrorData as CommsSendErrorData,
    CommsSendErrorDataInvalidCommand as CommsSendErrorDataInvalidCommand,
    CommsSendErrorDataPeerAdmissionDropped as CommsSendErrorDataPeerAdmissionDropped,
    CommsSendErrorDataPeerInputRejected as CommsSendErrorDataPeerInputRejected,
    CommsSendErrorDataPeerNotFoundOrNotTrusted as CommsSendErrorDataPeerNotFoundOrNotTrusted,
    CommsSendErrorDataPeerUnreachable as CommsSendErrorDataPeerUnreachable,
    CommsSendErrorDataPeerWakeRefused as CommsSendErrorDataPeerWakeRefused,
    CommsSendErrorDataSendAmbiguous as CommsSendErrorDataSendAmbiguous,
    CommsSendErrorDataSendFailed as CommsSendErrorDataSendFailed,
    CommsSendRequiredAction as CommsSendRequiredAction,
    PeerWakeRefusal as PeerWakeRefusal,
    DurableResumeHold as DurableResumeHold,
    GoalAttentionTarget as GoalAttentionTarget,
    GoalStatusRequest as GoalStatusRequest,
    GoalStatusResult as GoalStatusResult,
    McpAddParams as McpAddParams,
    McpHttpConfig as McpHttpConfig,
    McpHttpServerConfig as McpHttpServerConfig,
    McpHttpTransport as McpHttpTransport,
    McpLiveOpResponse as McpLiveOpResponse,
    McpReloadParams as McpReloadParams,
    McpRemoveParams as McpRemoveParams,
    McpServerConfig as McpServerConfig,
    McpStdioConfig as McpStdioConfig,
    McpStdioServerConfig as McpStdioServerConfig,
    MobBackendConfigInput as MobBackendConfigInput,
    MobBindHostParams as MobBindHostParams,
    MobBindHostResult as MobBindHostResult,
    MobCreateParams as MobCreateParams,
    MobCreateResult as MobCreateResult,
    MobDefinitionInput as MobDefinitionInput,
    MobEnsureMemberParams as MobEnsureMemberParams,
    MobEnsureMemberResult as MobEnsureMemberResult,
    MobEventRouterConfigInput as MobEventRouterConfigInput,
    MobExternalBackendConfigInput as MobExternalBackendConfigInput,
    MobFlowNodeInput as MobFlowNodeInput,
    MobFlowSpecInput as MobFlowSpecInput,
    MobFlowStepInput as MobFlowStepInput,
    MobFrameSpecInput as MobFrameSpecInput,
    MobHostStatus as MobHostStatus,
    MobHostsResult as MobHostsResult,
    MobGrantScopesParams as MobGrantScopesParams,
    MobGrantScopesResult as MobGrantScopesResult,
    MobGrantsResult as MobGrantsResult,
    MobHardCancelParams as MobHardCancelParams,
    MobHardCancelResult as MobHardCancelResult,
    MobStopMemberRunResult as MobStopMemberRunResult,
    StopRunResult as StopRunResult,
    CompactSessionResult as CompactSessionResult,
    MobCompactMemberResult as MobCompactMemberResult,
    MobMemberInboxResult as MobMemberInboxResult,
    WireMemberInboxQueuedRow as WireMemberInboxQueuedRow,
    WireMemberInboxInputRow as WireMemberInboxInputRow,
    WireMemberInboxDeliveredRow as WireMemberInboxDeliveredRow,
    WireMemberInboxSenderCounts as WireMemberInboxSenderCounts,
    MobKeepNotRecorded as MobKeepNotRecorded,
    MobReleaseMemberResult as MobReleaseMemberResult,
    MobReportingMember as MobReportingMember,
    MobRetireMemberResult as MobRetireMemberResult,
    WireCompactionRequestOutcome as WireCompactionRequestOutcome,
    RecallInputResult as RecallInputResult,
    WireQueuedInputRecall as WireQueuedInputRecall,
    WireNoActionRecord as WireNoActionRecord,
    ToolDispatchSettlementFailure as ToolDispatchSettlementFailure,
    WireRunStopContributor as WireRunStopContributor,
    WireRunStopReceipt as WireRunStopReceipt,
    MobLimitsSpecInput as MobLimitsSpecInput,
    MobMemberListEntryWire as MobMemberListEntryWire,
    MobMemberHistoryParams as MobMemberHistoryParams,
    MobMemberHistoryResult as MobMemberHistoryResult,
    MobMemberJobParams as MobMemberJobParams,
    MobMemberJobResult as MobMemberJobResult,
    MobMemberLiveChannelParams as MobMemberLiveChannelParams,
    MobMemberLiveControlParams as MobMemberLiveControlParams,
    MobMemberLiveOpenParams as MobMemberLiveOpenParams,
    MobMemberLiveStatusParams as MobMemberLiveStatusParams,
    MobMemberSpecWire as MobMemberSpecWire,
    MobOrchestratorInput as MobOrchestratorInput,
    MobProfileBindingInput as MobProfileBindingInput,
    MobProfileInput as MobProfileInput,
    ModelFallbackConfig as ModelFallbackConfig,
    ModelFallbackPolicy as ModelFallbackPolicy,
    ModelFallbackTarget as ModelFallbackTarget,
    ModelFallbackTrigger as ModelFallbackTrigger,
    WireMobRuntimeConfig as WireMobRuntimeConfig,
    MobReconcileParams as MobReconcileParams,
    MobReconcileReportWire as MobReconcileReportWire,
    MobReconcileResult as MobReconcileResult,
    MobRevokeHostParams as MobRevokeHostParams,
    MobRevokeHostResult as MobRevokeHostResult,
    MobRevokeScopesParams as MobRevokeScopesParams,
    MobRevokeScopesResult as MobRevokeScopesResult,
    MobRouteInstallsResult as MobRouteInstallsResult,
    MobSpawnManyFailedResult as MobSpawnManyFailedResult,
    MobSpawnManyFailureCause as MobSpawnManyFailureCause,
    MobSpawnManyParams as MobSpawnManyParams,
    MobSpawnManyResult as MobSpawnManyResult,
    MobSpawnManyResultEntry as MobSpawnManyResultEntry,
    MobSpawnManyResultPayload as MobSpawnManyResultPayload,
    MobSpawnManyResultStatus as MobSpawnManyResultStatus,
    MobSpawnManySpawnedResult as MobSpawnManySpawnedResult,
    MobSpawnParams as MobSpawnParams,
    MobSpawnPolicyInput as MobSpawnPolicyInput,
    MobSpawnReceiptWire as MobSpawnReceiptWire,
    MobSpawnSpecParams as MobSpawnSpecParams,
    MobStreamCursor as MobStreamCursor,
    MobForkMemberParams as MobForkMemberParams,
    MobForkMemberResult as MobForkMemberResult,
    MobSupervisorSpecInput as MobSupervisorSpecInput,
    MobToolConfigInput as MobToolConfigInput,
    MobTopologySpecInput as MobTopologySpecInput,
    MobTurnStartParams as MobTurnStartParams,
    MobWireMembersBatchEdge as MobWireMembersBatchEdge,
    MobWireMembersBatchParams as MobWireMembersBatchParams,
    MobWireMembersBatchResult as MobWireMembersBatchResult,
    MobWiringRulesInput as MobWiringRulesInput,
    PublicTurnToolOverlay as PublicTurnToolOverlay,
    LiveChannelParams as LiveChannelParams,
    LiveCloseResult as LiveCloseResult,
    LiveCommitInputParams as LiveCommitInputParams,
    LiveInputChunkWire as LiveInputChunkWire,
    # R5-10: re-export typed `LiveInputChunkWire` variants so SDK consumers
    # can construct typed chunks at the `LiveSendInputParams.chunk` slot
    # without dipping into `meerkat.generated.types`.
    LiveInputChunkWireAudio as LiveInputChunkWireAudio,
    LiveInputChunkWireText as LiveInputChunkWireText,
    LiveInputChunkWireImage as LiveInputChunkWireImage,
    LiveInputChunkWireVideoFrame as LiveInputChunkWireVideoFrame,
    LiveOpenParams as LiveOpenParams,
    LiveOpenResult as LiveOpenResult,
    LiveRefreshResult as LiveRefreshResult,
    LiveRefreshStatus as LiveRefreshStatus,
    LiveWebrtcAnswerParams as LiveWebrtcAnswerParams,
    LiveWebrtcAnswerResult as LiveWebrtcAnswerResult,
    LiveSendInputErrorData as LiveSendInputErrorData,
    LiveSendInputParams as LiveSendInputParams,
    LiveStatusResult as LiveStatusResult,
    LiveTruncateParams as LiveTruncateParams,
    # Public-safe realtime transcript union. The internal byte-bearing
    # `user_content_final` command is deliberately absent from this schema.
    RealtimeTranscriptEvent as RealtimeTranscriptEvent,
    RealtimeTranscriptEventItemObserved as RealtimeTranscriptEventItemObserved,
    RealtimeTranscriptEventItemSkipped as RealtimeTranscriptEventItemSkipped,
    RealtimeTranscriptEventUserTranscriptFinal as RealtimeTranscriptEventUserTranscriptFinal,
    RealtimeTranscriptEventAssistantTextDelta as RealtimeTranscriptEventAssistantTextDelta,
    RealtimeTranscriptEventAssistantTranscriptDelta as RealtimeTranscriptEventAssistantTranscriptDelta,
    RealtimeTranscriptEventAssistantTranscriptTruncated as RealtimeTranscriptEventAssistantTranscriptTruncated,
    RealtimeTranscriptEventAssistantTranscriptFinalText as RealtimeTranscriptEventAssistantTranscriptFinalText,
    RealtimeTranscriptEventAssistantTurnCompleted as RealtimeTranscriptEventAssistantTurnCompleted,
    RealtimeTranscriptEventAssistantTurnInterrupted as RealtimeTranscriptEventAssistantTurnInterrupted,
    RealtimeTranscriptEventAssistantTurnFailed as RealtimeTranscriptEventAssistantTurnFailed,
    RealtimeTranscriptRole as RealtimeTranscriptRole,
    # CC5/CC6: typed wire mirrors for the live `capabilities` + `continuity`
    # shapes. Re-exported alongside `LiveOpenResult` so SDK consumers can
    # reach the typed booleans (`image_in`, `video_in`, etc.) and the
    # discriminated continuity-mode union without dipping into the
    # `meerkat.generated.types` module.
    WireLiveChannelCapabilities as WireLiveChannelCapabilities,
    WireLiveContinuityMode as WireLiveContinuityMode,
    WireLiveContinuityModeFresh as WireLiveContinuityModeFresh,
    WireLiveContinuityModeTranscriptOnly as WireLiveContinuityModeTranscriptOnly,
    WireLiveContinuityModeDegraded as WireLiveContinuityModeDegraded,
    WireLiveContinuityModeProviderNativeResume as WireLiveContinuityModeProviderNativeResume,
    # The advisories on `LiveOpenResult`: an open vocabulary, so an unknown
    # advisory is kept as the string the server sent.
    WireLiveOpenAdvisory as WireLiveOpenAdvisory,
    WireControlScope as WireControlScope,
    WireFlowFailureDetail as WireFlowFailureDetail,
    WireFlowTurnOutcome as WireFlowTurnOutcome,
    WireGrantRecord as WireGrantRecord,
    # FIX-SDK-OBS: typed live-adapter observation discriminated union and
    # its supporting wire mirrors. Browser/Python clients can type-narrow
    # on the `observation` discriminator and read R5-4 identity fields
    # (`item_id`, `response_id`, `content_index`) on
    # `assistant_audio_chunk` plus the R5-9 `command_rejected` typed
    # channel-survives error variant.
    WireLiveAdapterObservation as WireLiveAdapterObservation,
    WireLiveAdapterObservationReady as WireLiveAdapterObservationReady,
    WireLiveAdapterObservationUserTranscriptFinal as WireLiveAdapterObservationUserTranscriptFinal,
    WireLiveAdapterObservationAssistantTextDelta as WireLiveAdapterObservationAssistantTextDelta,
    WireLiveAdapterObservationAssistantTranscriptDelta as WireLiveAdapterObservationAssistantTranscriptDelta,
    WireLiveAdapterObservationAssistantAudioChunk as WireLiveAdapterObservationAssistantAudioChunk,
    WireLiveAdapterObservationAssistantTranscriptFinal as WireLiveAdapterObservationAssistantTranscriptFinal,
    WireLiveAdapterObservationAssistantTranscriptTruncated as WireLiveAdapterObservationAssistantTranscriptTruncated,
    WireLiveAdapterObservationRealtimeTranscript as WireLiveAdapterObservationRealtimeTranscript,
    WireLiveAdapterObservationUserContentCommitted as WireLiveAdapterObservationUserContentCommitted,
    WireLiveAdapterObservationToolCallRequested as WireLiveAdapterObservationToolCallRequested,
    WireLiveAdapterObservationTurnInterrupted as WireLiveAdapterObservationTurnInterrupted,
    WireLiveAdapterObservationTurnCompleted as WireLiveAdapterObservationTurnCompleted,
    WireLiveAdapterObservationStatusChanged as WireLiveAdapterObservationStatusChanged,
    WireLiveAdapterObservationError as WireLiveAdapterObservationError,
    WireLiveAdapterObservationCommandRejected as WireLiveAdapterObservationCommandRejected,
    WireLiveAdapterObservationTurnFailed as WireLiveAdapterObservationTurnFailed,
    WireLiveResponseFailure as WireLiveResponseFailure,
    WireLiveResponseFailureStatus as WireLiveResponseFailureStatus,
    WireLiveAdapterStatus as WireLiveAdapterStatus,
    WireLiveAdapterErrorCode as WireLiveAdapterErrorCode,
    WireLiveConfigRejectionReason as WireLiveConfigRejectionReason,
    WireLiveConfigRejectionReasonChannelIdentitySwap as WireLiveConfigRejectionReasonChannelIdentitySwap,
    WireLiveConfigRejectionReasonNonRealtimeResolution as WireLiveConfigRejectionReasonNonRealtimeResolution,
    WireLiveConfigRejectionReasonImageInputNotImplemented as WireLiveConfigRejectionReasonImageInputNotImplemented,
    WireLiveConfigRejectionReasonImageInputUnsupportedMime as WireLiveConfigRejectionReasonImageInputUnsupportedMime,
    WireLiveConfigRejectionReasonImageInputContentMismatch as WireLiveConfigRejectionReasonImageInputContentMismatch,
    WireLiveConfigRejectionReasonImageInputInvalidBase64 as WireLiveConfigRejectionReasonImageInputInvalidBase64,
    WireLiveConfigRejectionReasonImageInputTooLarge as WireLiveConfigRejectionReasonImageInputTooLarge,
    WireLiveConfigRejectionReasonImageInputIdempotencyKeyInvalid as WireLiveConfigRejectionReasonImageInputIdempotencyKeyInvalid,
    WireLiveConfigRejectionReasonImageInputIdempotencyConflict as WireLiveConfigRejectionReasonImageInputIdempotencyConflict,
    WireLiveConfigRejectionReasonImageInputRequiresCommit as WireLiveConfigRejectionReasonImageInputRequiresCommit,
    WireLiveConfigRejectionReasonInputTooLarge as WireLiveConfigRejectionReasonInputTooLarge,
    WireLiveConfigRejectionReasonInputBackpressured as WireLiveConfigRejectionReasonInputBackpressured,
    WireLiveConfigRejectionReasonImageInputBackpressured as WireLiveConfigRejectionReasonImageInputBackpressured,
    WireLiveConfigRejectionReasonImageInputTransportUnsupported as WireLiveConfigRejectionReasonImageInputTransportUnsupported,
    WireLiveConfigRejectionReasonVideoFrameInputNotImplemented as WireLiveConfigRejectionReasonVideoFrameInputNotImplemented,
    WireLiveConfigRejectionReasonUnsupportedInputChunkVariant as WireLiveConfigRejectionReasonUnsupportedInputChunkVariant,
    WireLiveConfigRejectionReasonRefreshModelSwap as WireLiveConfigRejectionReasonRefreshModelSwap,
    WireLiveConfigRejectionReasonRefreshProviderSwap as WireLiveConfigRejectionReasonRefreshProviderSwap,
    WireLiveConfigRejectionReasonRefreshAudioConfigMismatch as WireLiveConfigRejectionReasonRefreshAudioConfigMismatch,
    WireLiveConfigRejectionReasonRefreshTranscriptRewriteRequiresReopen as WireLiveConfigRejectionReasonRefreshTranscriptRewriteRequiresReopen,
    WireLiveConfigRejectionReasonAudioInputFormatMismatch as WireLiveConfigRejectionReasonAudioInputFormatMismatch,
    WireLiveConfigRejectionReasonOther as WireLiveConfigRejectionReasonOther,
    WireLiveConfigRejectionReasonUnknown as WireLiveConfigRejectionReasonUnknown,
    WireLiveTransportBootstrap as WireLiveTransportBootstrap,
    WireLiveTransportBootstrapWebsocket as WireLiveTransportBootstrapWebsocket,
    WireLiveTransportBootstrapWebrtc as WireLiveTransportBootstrapWebrtc,
    WireLiveTransportBootstrapUnknown as WireLiveTransportBootstrapUnknown,
    WireAssistantBlock as WireAssistantBlock,
    WireAssistantBlockText as WireAssistantBlockText,
    WireAssistantBlockTranscript as WireAssistantBlockTranscript,
    WireAssistantBlockReasoning as WireAssistantBlockReasoning,
    WireAssistantBlockToolUse as WireAssistantBlockToolUse,
    WireAssistantBlockServerToolContent as WireAssistantBlockServerToolContent,
    WireAssistantBlockImage as WireAssistantBlockImage,
    WireAssistantBlockUnknown as WireAssistantBlockUnknown,
    WireTranscriptSource as WireTranscriptSource,
    WireTranscriptSourceSpoken as WireTranscriptSourceSpoken,
    WireTranscriptSourceUnknown as WireTranscriptSourceUnknown,
    WireLiveDegradationReason as WireLiveDegradationReason,
    WireProvider as WireProvider,
    RealtimeAudioChunk as RealtimeAudioChunk,
    RealtimeCapabilities as RealtimeCapabilities,
    RealtimeImageChunk as RealtimeImageChunk,
    RealtimeInputChunk as RealtimeInputChunk,
    RealtimeInputKind as RealtimeInputKind,
    RealtimeOutputKind as RealtimeOutputKind,
    RealtimeTextChunk as RealtimeTextChunk,
    RealtimeTurningMode as RealtimeTurningMode,
    RealtimeVideoChunk as RealtimeVideoChunk,
    RuntimeAcceptResult as RuntimeAcceptResult,
    RuntimeStateResult as RuntimeStateResult,
    WorkAttentionBinding as WorkAttentionBinding,
    WorkAttentionMode as WorkAttentionMode,
    WorkAttentionStatus as WorkAttentionStatus,
    WorkAttentionTarget as WorkAttentionTarget,
    WorkCompletionPolicy as WorkCompletionPolicy,
    WorkGraphStatus as WorkGraphStatus,
    WorkGraphPriority as WorkGraphPriority,
    WorkItemRef as WorkItemRef,
    WorkOwnerKey as WorkOwnerKey,
    WorkOwnerKind as WorkOwnerKind,
    WireAssistantImageRef as WireAssistantImageRef,
    WireAuthBindingRef as WireAuthBindingRef,
    WireContentBlock as WireContentBlock,
    WireContentInput as WireContentInput,
    WireHistoryRow as WireHistoryRow,
    WireHostBindPhase as WireHostBindPhase,
    WireHostBindingDescriptor as WireHostBindingDescriptor,
    WireHostBindingDescriptorKind as WireHostBindingDescriptorKind,
    WireHostCapabilityFlags as WireHostCapabilityFlags,
    WireHostRef as WireHostRef,
    WireGenerateImageExecutionPlan as WireGenerateImageExecutionPlan,
    WireGenerateImageRequest as WireGenerateImageRequest,
    WireImageGenerationToolResult as WireImageGenerationToolResult,
    WireImageOperationPhase as WireImageOperationPhase,
    WireInputState as WireInputState,
    WireMemberHistoryPageBody as WireMemberHistoryPageBody,
    WireMemberLifecycleCapabilities as WireMemberLifecycleCapabilities,
    WireMemberLaunchMode as WireMemberLaunchMode,
    WireMemberProgressSnapshot as WireMemberProgressSnapshot,
    WireMemberRef as WireMemberRef,
    WireMobBackendKind as WireMobBackendKind,
    WireMobKickoffNotices as WireMobKickoffNotices,
    WireMobMemberStatus as WireMobMemberStatus,
    WireMobProfile as WireMobProfile,
    WireMobRuntimeMode as WireMobRuntimeMode,
    WireMobToolConfig as WireMobToolConfig,
    WireNonPortableResourceKind as WireNonPortableResourceKind,
    WireProjectionProvenance as WireProjectionProvenance,
    WireReachability as WireReachability,
    WireMemberPreviewUnavailable as WireMemberPreviewUnavailable,
    WireMemberRegistrationHookCall as WireMemberRegistrationHookCall,
    WireMemberReloadRefusal as WireMemberReloadRefusal,
    WireMemberReloadRefusalRepairBlocked as WireMemberReloadRefusalRepairBlocked,
    WireMemberReloadRefusalUnknown as WireMemberReloadRefusalUnknown,
    WireMobDestroyIncompleteData as WireMobDestroyIncompleteData,
    WireMobDestroyMemberRefusal as WireMobDestroyMemberRefusal,
    WireMobDestroyReport as WireMobDestroyReport,
    WireMemberCustodyDeferral as WireMemberCustodyDeferral,
    WireMemberCustodyDeferralCause as WireMemberCustodyDeferralCause,
    WireMemberCustodyRestore as WireMemberCustodyRestore,
    WireRouteInstallObligation as WireRouteInstallObligation,
    WireRuntimeBinding as WireRuntimeBinding,
    WireToolAccessPolicy as WireToolAccessPolicy,
    WireToolFilter as WireToolFilter,
    WireTrustedPeerIdentity as WireTrustedPeerIdentity,
    WireTrustedPeerIdentityEd25519PublicKey as WireTrustedPeerIdentityEd25519PublicKey,
)

# The request schema emits this literal inline on
# ``MobMemberLiveOpenParams.transport``. Keep one public spelling for the
# high-level client and mob wrappers; a conformance test pins it to the
# generated field so schema drift cannot silently widen this alias.
MobMemberLiveTransport = Literal["websocket", "webrtc"]

PeerId = NewType("PeerId", str)
"""Canonical comms routing identity for a peer."""

PeerCorrelationId = NewType("PeerCorrelationId", str)
"""Canonical request/response correlation identity for peer interactions."""

# Re-export Usage from events so there's a single canonical definition.
from .events import (  # noqa: F401
    Event,
    ProviderTokenAccounting as ProviderTokenAccounting,
    RealtimeMessageOrigin,
    SkillResolutionFailureReason,
    Usage as Usage,
)


# ---------------------------------------------------------------------------
# Skill references (v2.1)
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class SkillKey:
    """Structured skill identifier (source UUID + skill name)."""

    source_uuid: str
    skill_name: str


SkillRef = SkillKey
"""A skill reference, expressed as a structured :class:`SkillKey`."""


class TextBlock(TypedDict):
    type: Literal["text"]
    text: str


class InlineImageBlock(TypedDict, total=False):
    type: Literal["image"]
    media_type: str
    source: Literal["inline"]
    data: str


class BlobImageBlock(TypedDict):
    type: Literal["image"]
    media_type: str
    source: Literal["blob"]
    blob_id: str


class InlineVideoBlock(TypedDict, total=False):
    type: Literal["video"]
    media_type: str
    duration_ms: int
    source: Literal["inline"]
    data: str


class UriVideoBlock(TypedDict):
    type: Literal["video"]
    media_type: str
    duration_ms: int
    source: Literal["uri"]
    uri: str


ContentBlock = Union[
    TextBlock, InlineImageBlock, BlobImageBlock, InlineVideoBlock, UriVideoBlock
]
"""A multimodal content block accepted by input-bearing APIs."""

ContentInput = str | list[ContentBlock]
"""Canonical content input accepted by input-bearing APIs."""


class SystemPromptDisable(TypedDict):
    """Wire form that explicitly suppresses inherited system-prompt sources."""

    action: Literal["disable"]


SystemPromptOverride = str | SystemPromptDisable
"""Per-session system-prompt policy.

Omit the create-session argument (or pass ``None``) to inherit configured prompt
sources, pass any string (including ``""``) to set an explicit prompt, or pass
``{"action": "disable"}`` to suppress inherited prompt sources.
"""


class AuthBindingOverrideSet(TypedDict):
    """Switch the session to the binding in ``value``."""

    action: Literal["set"]
    value: WireAuthBindingRef | dict[str, str]


class AuthBindingOverrideClear(TypedDict):
    """Drop the session's binding."""

    action: Literal["clear"]


TurnAuthBindingOverride = (
    WireAuthBindingRef
    | dict[str, str]
    | AuthBindingOverrideSet
    | AuthBindingOverrideClear
)
"""Per-turn auth-binding override, the ``turn/start`` wire's Set/Clear tri-state.

A binding ref (or :class:`AuthBindingOverrideSet`) switches the session to that
binding from this turn on, :class:`AuthBindingOverrideClear` drops the
session's binding, and omitting the argument keeps the current one.
"""

# Transcript history uses the generated wire projection rather than the
# input-bearing block union above. History may carry structured/unknown blocks
# and server-owned provenance that an input constructor does not expose.
SessionContentBlock = WireContentBlock
SessionContentInput = WireContentInput

TranscriptUserRole = Literal[
    "conversational",
    "compaction_summary",
    "injected_context",
]


@dataclass(frozen=True, slots=True)
class BlobPayload:
    """Raw blob bytes fetched by blob id."""

    blob_id: str = ""
    media_type: str = ""
    data_base64: str = ""


# ---------------------------------------------------------------------------
# Domain types
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class SchemaWarning:
    """Warning emitted when structured output doesn't match a provider's schema rules."""

    provider: str = ""
    path: str = ""
    message: str = ""


@dataclass(frozen=True, slots=True)
class SourceHealthSnapshot:
    """Runtime health snapshot for skill source resolution."""

    state: str = ""
    invalid_ratio: float = 0.0
    invalid_count: int = 0
    total_count: int = 0
    failure_streak: int = 0
    handshake_failed: bool = False


@dataclass(frozen=True, slots=True)
class SkillQuarantineDiagnostic:
    """Diagnostic details for a single quarantined skill entry."""

    source_uuid: str = ""
    skill_id: str = ""
    location: str = ""
    error_code: str = ""
    error_class: str = ""
    message: str = ""
    first_seen_unix_secs: int = 0
    last_seen_unix_secs: int = 0


@dataclass(frozen=True, slots=True)
class SkillRuntimeDiagnostics:
    """Runtime diagnostics emitted by the Rust skill subsystem."""

    source_health: SourceHealthSnapshot = field(default_factory=SourceHealthSnapshot)
    quarantined: list[SkillQuarantineDiagnostic] = field(default_factory=list)
    collection_fault: Any | None = None


@dataclass(frozen=True, slots=True)
class SkillResolutionFailure:
    """A skill that a session's build asked for and left out: the skill and why.

    These are the two members of the ``skill_resolution_failed`` event.
    """

    skill_key: SkillKey | None = None
    reason: SkillResolutionFailureReason | None = None


@dataclass(frozen=True, slots=True)
class RunResult:
    """Result of an agent session creation or turn.

    Replaces ``WireRunResult``.  All fields use native Python types.
    """

    session_id: str = ""
    text: str = ""
    turns: int = 0
    tool_calls: int = 0
    #: Session-cumulative usage. Take the latest value; never sum across runs.
    usage: Usage = field(default_factory=Usage)
    terminal_cause_kind: str | None = None
    session_ref: str | None = None
    structured_output: Any = None
    extraction_error: ExtractionError | None = None
    schema_warnings: list[SchemaWarning] | None = None
    skill_diagnostics: SkillRuntimeDiagnostics | None = None
    #: Usage of this run alone: the session total's change over the run.
    run_usage: Usage | None = None
    #: One row per provider request this run made, in order, each with its
    #: ``accounting`` (tool-loop calls, extraction and compaction summaries).
    request_usage: list[Usage] | None = None
    #: What the run did with the session's reasoning effort level: the
    #: level requested and each distinct resolution sent. ``None`` when
    #: the session has no level.
    reasoning_effort: ReasoningEffortReport | None = None
    #: The skills the session's build asked for and left out. The run went
    #: on without them. ``None`` when nothing was reported; a server before
    #: 0.9.23 never reports on a call that does not stream.
    skill_resolution_failures: list[SkillResolutionFailure] | None = None


HelpExecutionMode = Literal["explain_only", "plan_execution"]


class HelpRequest(TypedDict):
    question: str
    prompt: NotRequired[str]
    execution_mode: NotRequired[HelpExecutionMode]
    model: NotRequired[str]
    provider: NotRequired[str]
    max_tokens: NotRequired[int]


@dataclass(frozen=True, slots=True)
class ExtractionError:
    """Structured-output extraction failure after a completed main run."""

    last_output: str = ""
    attempts: int = 0
    reason: str = ""


@dataclass(frozen=True, slots=True)
class SessionInfo:
    """Session identity and shared metadata.

    Shared base for session summary/detail responses.
    """

    session_id: str = ""
    session_ref: str | None = None
    created_at: int = 0
    updated_at: int = 0
    message_count: int = 0
    labels: dict[str, str] = field(default_factory=dict)
    is_active: bool = False


@dataclass(frozen=True, slots=True)
class SessionSummary(SessionInfo):
    """Summary returned by :meth:`~meerkat.MeerkatClient.list_sessions`."""

    total_tokens: int = 0


@dataclass(frozen=True, slots=True)
class SessionDetails(SessionInfo):
    """Details returned by :meth:`~meerkat.MeerkatClient.read_session`."""

    model: str = ""
    provider: str = ""
    last_assistant_text: str | None = None
    resolved_capabilities: ResolvedModelCapabilities | None = None


class ExternalEventOutcome(TypedDict, total=False):
    """Outcome payload returned by `session/external_event`."""

    outcome_type: str
    input_id: str
    existing_id: str
    reason: str
    state: dict[str, Any] | None


class ScheduleRecord(TypedDict):
    """Canonical flattened schedule payload returned by ``schedule/*``."""

    schedule_id: str
    phase: Literal["active", "paused", "deleted"]
    revision: int
    trigger: dict[str, Any]
    target: dict[str, Any]
    misfire_policy: dict[str, Any]
    overlap_policy: Literal["allow_concurrent", "skip_if_running"]
    missing_target_policy: Literal["skip", "mark_misfired"]
    next_occurrence_ordinal: int
    planning_horizon_days: int
    planning_horizon_occurrences: int
    created_at_utc: str
    updated_at_utc: str
    labels: dict[str, str]
    superseded_ack_ids: list[str]
    name: NotRequired[str | None]
    description: NotRequired[str | None]
    planning_cursor_utc: NotRequired[str | None]
    deleted_at_utc: NotRequired[str | None]
    # Beside the released keys; each is None where it does not apply.
    # ``ended`` ({"reason", "at_utc"}) is answered by a read (get, list).
    expires_at_utc: NotRequired[str | None]
    ended: NotRequired[dict[str, Any] | None]
    # ``overdue`` is open on a read ("each", "latest_only", or a choice a
    # later release added, kept as it came) and closed on a write.
    overdue: NotRequired[str | None]
    # What each wake of the schedule reads for the turn it wakes: a list of
    # {"kind": "work_item", "id": ...} (read when the wake is delivered) and
    # {"kind": "file", "path": ...} (named, not carried). Open on a read: a
    # reference of a kind a later release added is kept as it came. Closed
    # on a write.
    read_at_wake: NotRequired[list[dict[str, Any]] | None]
    # The name of the condition the host checks before each occurrence
    # fires, and the id of the schedule that takes this one's place once it
    # has expired (an ended schedule's ``ended`` names it too).
    condition: NotRequired[str | None]
    successor: NotRequired[str | None]


class ScheduleOccurrenceRecord(TypedDict):
    """Canonical schedule occurrence payload."""

    occurrence_id: str
    schedule_id: str
    schedule_revision: int
    occurrence_ordinal: int
    phase: Literal[
        "pending",
        "claimed",
        "dispatching",
        "awaiting_completion",
        "completed",
        "skipped",
        "misfired",
        "superseded",
        "delivery_failed",
    ]
    due_at_utc: str
    trigger_snapshot: dict[str, Any]
    target_snapshot: dict[str, Any]
    misfire_policy: dict[str, Any]
    overlap_policy: Literal["allow_concurrent", "skip_if_running"]
    missing_target_policy: Literal["skip", "mark_misfired"]
    attempt_count: int
    created_at_utc: str
    claimed_by: NotRequired[str | None]
    lease_expires_at_utc: NotRequired[str | None]
    delivery_correlation_id: NotRequired[str | None]
    last_receipt: NotRequired[dict[str, Any] | None]
    failure_class: NotRequired[str | None]
    runtime_outcome: NotRequired[dict[str, Any] | None]
    failure_detail: NotRequired[str | None]
    claimed_at_utc: NotRequired[str | None]
    dispatched_at_utc: NotRequired[str | None]
    completed_at_utc: NotRequired[str | None]
    superseded_by_revision: NotRequired[int | None]
    superseded_by_occurrence: NotRequired[str | None]
    missed_due_times: NotRequired[int | None]
    # True for an occurrence that ended skipped because its schedule's
    # condition was not met when it was due to fire; None otherwise.
    condition_not_met: NotRequired[bool | None]


class ScheduleListResult(TypedDict):
    schedules: list[ScheduleRecord]


class ScheduleOccurrencesResult(TypedDict):
    occurrences: list[ScheduleOccurrenceRecord]


class ScheduleToolsResult(TypedDict):
    tools: list[dict[str, Any]]


class ScheduleToolCall(TypedDict, total=False):
    name: str
    arguments: Any


# `WorkGraphStatus` and `WorkGraphPriority` are generated from the WorkItem
# schema's closed enums and imported/re-exported from `.generated.types` above
# (dogma row #256). They are no longer hand-declared here.
# Generated closed unions for edge and event kinds (re-exported wire types).
from .generated.types import WorkEdgeKind as WorkEdgeKind  # noqa: E402
from .generated.types import WorkGraphEventKind as WorkGraphEventKind  # noqa: E402

# K21: the workgraph read shapes are fully generated (including the promoted
# inline-object types `WorkItemOwner` / `WorkItemClaim` /
# `WorkItemExternalRef`) and carry fail-closed `from_wire` parsers. The hand
# TypedDict twins (`WorkGraphOwner*`, `WorkGraphClaim`, `ExternalWorkRef`,
# hand `WorkEvidenceRef`/`WorkItem`) are deleted.
from .generated.types import WorkItem as WorkItem  # noqa: E402
from .generated.types import WorkItemOwner as WorkItemOwner  # noqa: E402
# An item with its targets (`finish_by`): a new type beside `WorkItem`, which
# is as it was released. The client's readers answer `WorkItem`.
from .generated.types import WorkItemView as WorkItemView  # noqa: E402
from .generated.types import WorkItemClaim as WorkItemClaim  # noqa: E402
from .generated.types import WorkItemExternalRef as WorkItemExternalRef  # noqa: E402
from .generated.types import WorkEvidenceRef as WorkEvidenceRef  # noqa: E402
from .generated.types import WorkEvidenceKind as WorkEvidenceKind  # noqa: E402

# Re-exports of the generated wire types — the signature-parity gate enforces
# that workgraph wrappers consume the generated shapes, not hand mirrors.
from .generated.types import WorkEdge as WorkEdge  # noqa: E402
from .generated.types import WorkGraphEvent as WorkGraphEvent  # noqa: E402
from .generated.types import ConfigEnvelope as ConfigEnvelope  # noqa: E402
from .generated.types import WorkGraphItemsResponse as WorkGraphItemsResponse  # noqa: E402
from .generated.types import WorkGraphEventsResponse as WorkGraphEventsResponse  # noqa: E402
from .generated.types import WorkGraphEventRecord as WorkGraphEventRecord  # noqa: E402
from .generated.types import WorkGraphFeedPage as WorkGraphFeedPage  # noqa: E402

# The typed read of waits (`workgraph/waits`): its request, its answer, one
# row of it, and the five words a row holds.
from .generated.types import WorkWaitCondition as WorkWaitCondition  # noqa: E402
from .generated.types import WorkWaitEndedBy as WorkWaitEndedBy  # noqa: E402
from .generated.types import WorkWaitOn as WorkWaitOn  # noqa: E402
from .generated.types import WorkWaitState as WorkWaitState  # noqa: E402
from .generated.types import WorkWaitStatusPage as WorkWaitStatusPage  # noqa: E402
from .generated.types import WorkWaitStatusRequest as WorkWaitStatusRequest  # noqa: E402
from .generated.types import WorkWaitStatusRow as WorkWaitStatusRow  # noqa: E402
from .generated.types import WorkWaitWakeState as WorkWaitWakeState  # noqa: E402

# Re-export of the generated wire type — the contract inventory gate enforces
# that the snapshot wrapper consumes the generated shape, not a hand mirror.
from .generated.types import WorkGraphSnapshot as WorkGraphSnapshot  # noqa: E402

# Generated request/filter wire types for the workgraph read APIs
# (see WorkGraphSnapshot note above).
from .generated.types import WorkGraphIdParams as WorkGraphIdParams  # noqa: E402
from .generated.types import WorkItemFilter as WorkItemFilter  # noqa: E402
from .generated.types import ReadyWorkFilter as ReadyWorkFilter  # noqa: E402
from .generated.types import WorkGraphSnapshotFilter as WorkGraphSnapshotFilter  # noqa: E402
from .generated.types import WorkGraphEventFilter as WorkGraphEventFilter  # noqa: E402

# Generated wire types for the work order reads (`workgraph/orders/get`,
# `workgraph/orders/list`). The hand-written readers that check them are in
# `meerkat.work_orders`.
from .generated.types import ProposedWorkItem as ProposedWorkItem  # noqa: E402
from .generated.types import WorkMemberSeat as WorkMemberSeat  # noqa: E402
from .generated.types import WireWorkOrderRefusal as WireWorkOrderRefusal  # noqa: E402
from .generated.types import WorkOrderCarried as WorkOrderCarried  # noqa: E402
from .generated.types import WorkOrderDesignation as WorkOrderDesignation  # noqa: E402
from .generated.types import WorkOrderEventKind as WorkOrderEventKind  # noqa: E402
from .generated.types import WorkOrderFilter as WorkOrderFilter  # noqa: E402
from .generated.types import WorkOrderIdParams as WorkOrderIdParams  # noqa: E402
from .generated.types import WorkOrderKind as WorkOrderKind  # noqa: E402
from .generated.types import WorkOrderParty as WorkOrderParty  # noqa: E402
from .generated.types import WorkOrderRead as WorkOrderRead  # noqa: E402
from .generated.types import WorkOrderRefusalCode as WorkOrderRefusalCode  # noqa: E402
from .generated.types import WorkOrderRole as WorkOrderRole  # noqa: E402
from .generated.types import WorkOrdersResult as WorkOrdersResult  # noqa: E402
from .generated.types import WorkOrderStanding as WorkOrderStanding  # noqa: E402
from .generated.types import WorkOrderState as WorkOrderState  # noqa: E402

# Generated register wire types for keyed input, history and citation.
# The hand-written readers that check them are
# in `meerkat.work_register`.
from .generated.types import WireWorkRegisterRefusal as WireWorkRegisterRefusal  # noqa: E402
from .generated.types import WorkActorRecord as WorkActorRecord  # noqa: E402
from .generated.types import WorkActorSource as WorkActorSource  # noqa: E402
from .generated.types import WorkDeciderBinding as WorkDeciderBinding  # noqa: E402
from .generated.types import WorkDecisionGrant as WorkDecisionGrant  # noqa: E402
from .generated.types import WorkDelegationRead as WorkDelegationRead  # noqa: E402
from .generated.types import WorkGrantSource as WorkGrantSource  # noqa: E402
from .generated.types import WorkParticipant as WorkParticipant  # noqa: E402
from .generated.types import WorkParticipantRole as WorkParticipantRole  # noqa: E402
from .generated.types import WorkProposal as WorkProposal  # noqa: E402
from .generated.types import WorkProposalAnswer as WorkProposalAnswer  # noqa: E402
from .generated.types import WorkProposalState as WorkProposalState  # noqa: E402
from .generated.types import WorkRegisterReadback as WorkRegisterReadback  # noqa: E402
from .generated.types import WorkRegisterReadParams as WorkRegisterReadParams  # noqa: E402
from .generated.types import WorkRegisterRefusalCode as WorkRegisterRefusalCode  # noqa: E402
from .generated.types import WorkRegisterRole as WorkRegisterRole  # noqa: E402
from .generated.types import WorkResponsibility as WorkResponsibility  # noqa: E402
from .generated.types import WorkResponsibilityState as WorkResponsibilityState  # noqa: E402
from .generated.types import WorkResponsibilityTenure as WorkResponsibilityTenure  # noqa: E402
from .generated.types import WorkRuling as WorkRuling  # noqa: E402
from .generated.types import WorkRulingException as WorkRulingException  # noqa: E402
from .generated.types import WorkRulingRead as WorkRulingRead  # noqa: E402
from .generated.types import WorkRulingState as WorkRulingState  # noqa: E402
from .generated.types import WorkVerdict as WorkVerdict  # noqa: E402

WorkDecisionCertainty = _wire_types.WorkDecisionCertainty
WorkDecisionDuration = _wire_types.WorkDecisionDuration
WorkDecisionInterpretation = _wire_types.WorkDecisionInterpretation
WorkDecisionStrength = _wire_types.WorkDecisionStrength
WorkRegisterCitation = _wire_types.WorkRegisterCitation
WorkRegisterCiteParams = _wire_types.WorkRegisterCiteParams
WorkAdmission = _wire_types.WorkAdmission
WorkAdmissionKey = _wire_types.WorkAdmissionKey
WorkDecisionAuthority = _wire_types.WorkDecisionAuthority
WorkDecisionIdentity = _wire_types.WorkDecisionIdentity
WorkDecisionSubject = _wire_types.WorkDecisionSubject
WorkDecisionSubjectId = _wire_types.WorkDecisionSubjectId
WorkDecisionTerms = _wire_types.WorkDecisionTerms
WorkRegisterInput = _wire_types.WorkRegisterInput
WorkRegisterInputParams = _wire_types.WorkRegisterInputParams
WorkRegisterOutcome = _wire_types.WorkRegisterOutcome
WorkRegisterReceipt = _wire_types.WorkRegisterReceipt
WorkRegisterStep = _wire_types.WorkRegisterStep
WorkRulingRevocation = _wire_types.WorkRulingRevocation
WorkRulingSpend = _wire_types.WorkRulingSpend


class MobEventCursorEntry(TypedDict, total=False):
    cursor: int
    event: dict[str, Any]


class MobEventsResult(TypedDict):
    events: list[Any]


MobControlScope = Literal[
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
]


MobGrantRecord = TypedDict(
    "MobGrantRecord",
    {
        "principal": str,
        "scopes": list[MobControlScope],
        "expires_at_ms": NotRequired[int],
    },
)


class MobProfileTools(TypedDict, total=False):
    builtins: bool
    shell: bool
    comms: bool
    memory: bool
    mob: bool
    schedule: bool
    mcp: list[str]
    # Gives the profile's members that a mob places on another host the four
    # work order tools of a placed member. Left out, the profile gives none.
    placed_work_orders: bool


class MobProfile(TypedDict, total=False):
    model: str
    provider: str | None
    self_hosted_server_id: str | None
    image_generation_provider: str | None
    auto_compact_threshold: int | None
    resume_overrides: list[str]
    skills: list[str]
    tools: MobProfileTools
    peer_description: str
    external_addressable: bool
    backend: str | None
    runtime_mode: str
    max_inline_peer_notifications: int | None
    output_schema: dict[str, Any] | None
    provider_params: dict[str, Any] | None


class StoredMobProfile(TypedDict):
    name: str
    profile: MobProfile
    revision: int
    created_at: str
    updated_at: str


class DeletedMobProfile(TypedDict):
    name: str
    deleted_revision: int


class ResolvedModelCapabilities(TypedDict):
    vision: bool
    image_input: bool
    image_tool_results: bool
    inline_video: bool
    realtime: bool
    web_search: bool
    image_generation: bool


class ModelProfile(TypedDict):
    model_family: str
    vision: bool
    image_input: bool
    image_tool_results: bool
    supports_temperature: bool
    supports_thinking: bool
    supports_reasoning: bool
    inline_video: bool
    realtime: bool
    supports_web_search: bool
    image_generation: bool
    params_schema: dict[str, Any]
    #: The levels the provider-neutral ``reasoning_effort`` option accepts for
    #: the model on its provider's own API, lowest first; empty when the model
    #: takes no level there. Absent when no source states them (a self-hosted
    #: model, a model with no catalog row). A route that answers for itself (a
    #: GitHub Copilot account's model list) can accept other levels: a refused
    #: request names that route's own.
    reasoning_effort_levels: NotRequired[list[str]]


class CatalogModelEntry(TypedDict, total=False):
    id: str
    display_name: str
    tier: str
    context_window: int | None
    max_output_tokens: int | None
    server_id: str | None
    profile: ModelProfile | None


class ProviderCatalog(TypedDict):
    provider: str
    default_model_id: str
    models: list[CatalogModelEntry]


class ContractVersion(TypedDict):
    major: int
    minor: int
    patch: int


class ModelsCatalogResponse(TypedDict):
    contract_version: ContractVersion
    providers: list[ProviderCatalog]


@dataclass(frozen=True, slots=True)
class SessionToolResult:
    """Tool result captured in transcript history."""

    tool_use_id: str = ""
    content: SessionContentInput = ""
    is_error: bool = False
    settlement_failures: list[ToolDispatchSettlementFailure] = field(default_factory=list)


@dataclass(frozen=True, slots=True)
class SessionAssistantBlock:
    """Ordered block inside a block-assistant transcript message.

    `block_type` carries the lane discriminator (``text``, ``transcript``,
    ``reasoning``, ``tool_use``, ``server_tool_content``, ``image``, ...).
    For ``transcript`` blocks ``source`` records the originating lane
    (today: ``spoken``); both ``text`` and ``transcript`` blocks expose
    their rendered string in ``text``.
    """

    block_type: str = ""
    text: str | None = None
    id: str | None = None
    name: str | None = None
    args: Any = None
    image_id: str | None = None
    blob_id: str | None = None
    media_type: str | None = None
    width: int | None = None
    height: int | None = None
    revised_prompt: dict[str, Any] | None = None
    meta: dict[str, Any] | None = None
    # Lane provenance for ``transcript`` blocks. Unknown future provenance
    # keeps its generated debug payload instead of being coerced to spoken.
    source: WireTranscriptSource | None = None
    raw: dict[str, Any] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class SystemPromptVersionIdentity:
    """Durable key and version carried by one system-prompt history row."""

    key: str = ""
    version: int = 0


@dataclass(frozen=True, slots=True)
class SessionMessage:
    """Canonical transcript message returned by session history APIs."""

    role: str = ""
    created_at: str = ""
    kind: str | None = None
    body: str | None = None
    content: SessionContentInput | None = None
    transcript_role: TranscriptUserRole | None = None
    stop_reason: str | None = None
    interaction_id: str | None = None
    run_id: str | None = None
    # Session-scoped occurrence id of a ``block_assistant`` row, equal to the
    # ``assistant_message_id`` its live events carried. Join live rows to
    # history by this id; it implies nothing about position. The row is
    # committed exactly because history carries the id; ``turn_completed`` is
    # not the commit. Restoring a transcript revision keeps the restored rows'
    # ids, and rows a live display-text drain committed have one. ``None`` on
    # rows committed before 0.8.45, on rows the realtime transcript
    # materializer committed (see ``realtime_origin``), and on rows a rewrite
    # or fork edit replaced.
    assistant_message_id: str | None = None
    # Realtime provenance of a ``block_assistant`` row the realtime transcript
    # materializer committed, in the generated wire shape. Its
    # ``provider_item_ids`` are the provider item ids the live transport's
    # realtime observations carry, so a realtime row pairs with its live
    # rendering by provider item id. ``None`` on every other row.
    realtime_origin: RealtimeMessageOrigin | None = None
    prompt_version: SystemPromptVersionIdentity | None = None
    instruction_activation: InstructionActivationIdentity | None = None
    blocks: list[SessionAssistantBlock] = field(default_factory=list)
    results: list[SessionToolResult] = field(default_factory=list)
    raw: dict[str, Any] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class SessionHistory:
    """Paginated transcript page for a session."""

    session_id: str = ""
    session_ref: str | None = None
    message_count: int = 0
    offset: int = 0
    limit: int | None = None
    has_more: bool = False
    messages: list[SessionMessage] = field(default_factory=list)


@dataclass(frozen=True, slots=True)
class SessionTranscriptRevision:
    """Paginated transcript page for a retained immutable revision."""

    session_id: str = ""
    session_ref: str | None = None
    revision: str = ""
    head_revision: str = ""
    message_count: int = 0
    offset: int = 0
    limit: int | None = None
    has_more: bool = False
    messages: list[SessionMessage] = field(default_factory=list)


@dataclass(frozen=True, slots=True)
class SessionTranscriptRevisionEntry:
    """One transcript rewrite commit in a session's revision graph."""

    revision: str = ""
    parent_revision: str = ""
    actor: str | None = None
    reason: str = ""
    committed_at: int = 0


@dataclass(frozen=True, slots=True)
class SessionTranscriptRevisionList:
    """Ordered (oldest-first) transcript revision commit list for a session."""

    head_revision: str = ""
    entries: list[SessionTranscriptRevisionEntry] = field(default_factory=list)


TranscriptEditRunningBehavior = Literal["reject"]
"""Behavior for transcript edit requests when the source session has active work."""

ForkInstructionPolicy = Literal[
    "require_explicit_activation", "reactivate_inherited", "refuse"
]
"""What a fork does with the instruction activations its child inherits.

``require_explicit_activation`` (the default) and ``refuse`` refuse a
``session/fork_at`` or ``session/fork_replace`` whose child would inherit
activations; ``reactivate_inherited`` re-activates them in the child."""


class TranscriptMessageReplacement(TypedDict):
    type: Literal["message"]
    message: dict[str, Any]


class TranscriptUserContentBlockReplacement(TypedDict):
    type: Literal["user_content_block"]
    block_index: int
    block: SessionContentBlock


class TranscriptAssistantBlockReplacement(TypedDict):
    type: Literal["assistant_block"]
    block_index: int
    block: dict[str, Any]


class TranscriptToolResultContentBlockReplacement(TypedDict):
    type: Literal["tool_result_content_block"]
    result_index: int
    block_index: int
    block: SessionContentBlock


TranscriptReplacement = (
    TranscriptMessageReplacement
    | TranscriptUserContentBlockReplacement
    | TranscriptAssistantBlockReplacement
    | TranscriptToolResultContentBlockReplacement
)
"""Typed transcript replacement used to create an edited session fork."""


class TranscriptMessageRangeSelection(TypedDict):
    type: Literal["message_range"]
    start: int
    end: int


TranscriptRewriteSelection = TranscriptMessageRangeSelection
"""Concrete transcript selection for same-session rewrite."""


class TranscriptRewriteReason(TypedDict):
    kind: str
    note: NotRequired[str | None]


class TranscriptRewriteSystemMessage(TypedDict):
    role: Literal["system"]
    content: str
    created_at: NotRequired[str]


class TranscriptRewriteSystemNoticeMessage(TypedDict):
    role: Literal["system_notice"]
    kind: str
    body: NotRequired[str | None]
    content: NotRequired[str]
    blocks: NotRequired[list[dict[str, Any]]]
    created_at: NotRequired[str]


class TranscriptRewriteUserMessage(TypedDict):
    role: Literal["user"]
    content: SessionContentInput
    transcript_role: NotRequired[TranscriptUserRole]
    created_at: NotRequired[str]


class TranscriptRewriteBlockAssistantMessage(TypedDict):
    role: Literal["block_assistant"]
    blocks: list[dict[str, Any]]
    stop_reason: NotRequired[str]
    created_at: NotRequired[str]


class TranscriptRewriteToolResultsMessage(TypedDict):
    role: Literal["tool_results"]
    results: list[dict[str, Any]]
    created_at: NotRequired[str]


TranscriptRewriteMessage = (
    TranscriptRewriteSystemMessage
    | TranscriptRewriteSystemNoticeMessage
    | TranscriptRewriteUserMessage
    | TranscriptRewriteBlockAssistantMessage
    | TranscriptRewriteToolResultsMessage
)
"""Public transcript message accepted by same-session rewrite APIs."""

TranscriptRewriteInputMessage = TranscriptRewriteMessage | SessionMessage
"""Public rewrite input; accepts raw rewrite messages or SDK-read session messages."""


ForkCacheProvider = Literal["anthropic", "openai", "gemini", "self_hosted", "other"]
ForkCacheLoweredRequestEncoding = Literal[
    "anthropic_messages_json",
    "open_ai_responses_json",
    "open_ai_chat_completions_json",
    "gemini_generate_content_json",
]
ForkCacheTtl = Literal[
    "five_minutes",
    "one_hour",
    "thirty_minutes",
    "twenty_four_hours",
    "provider_default",
    "twelve_hours",
]
# A cache lifetime this SDK does not know, as the server sent it: the evidence
# vocabulary grows with provider cache lifetimes, and an unknown value is
# surfaced, not refused.
ForkCacheTtlUnknown = TypedDict("ForkCacheTtlUnknown", {"unknown": str})
ForkCacheInheritanceUnavailableReason = Literal[
    "no_authored_breakpoint_at_boundary",
    "provider_model_mismatch",
    "target_identity_unresolved",
    "target_lowering_unavailable",
    "rendered_prefix_projection_unavailable",
    "authored_evidence_invalid",
]


@dataclass(frozen=True, slots=True)
class ForkCacheBreakpointBoundary:
    """Canonical transcript boundary with an authored cache breakpoint."""

    kind: Literal["system_profile_prefix", "transcript_after"]
    message_count: int


@dataclass(frozen=True, slots=True)
class ForkCacheLoweredRequestProvenance:
    """Provenance of the fully lowered provider request body."""

    provider: ForkCacheProvider
    encoding: ForkCacheLoweredRequestEncoding
    body_sha256: tuple[int, ...]


@dataclass(frozen=True, slots=True)
class ForkAuthoredCacheBreakpoint:
    """Provider-authored evidence for a cache-compatible boundary."""

    provider: ForkCacheProvider
    model: str
    boundary: ForkCacheBreakpointBoundary
    canonical_prefix_sha256: str
    canonical_prefix_bytes: int
    rendered_prefix_sha256: str
    rendered_prefix_bytes: int
    lowered_request_provenance: ForkCacheLoweredRequestProvenance
    ttl: ForkCacheTtl | ForkCacheTtlUnknown


@dataclass(frozen=True, slots=True)
class ForkPoint:
    """Verified provider-cache-compatible durable transcript fork point."""

    message_count: int
    authored_cache_breakpoint: ForkAuthoredCacheBreakpoint


@dataclass(frozen=True, slots=True)
class ForkCacheInheritanceAvailable:
    """A fork inherited cache evidence at an authored breakpoint."""

    fork_point: ForkPoint
    status: Literal["available"] = "available"


@dataclass(frozen=True, slots=True)
class ForkCacheInheritanceUnavailable:
    """A valid durable fork could not inherit provider cache evidence."""

    message_count: int
    reason: ForkCacheInheritanceUnavailableReason
    status: Literal["unavailable"] = "unavailable"


ForkCacheInheritance = (
    ForkCacheInheritanceAvailable | ForkCacheInheritanceUnavailable
)
"""Exact provider cache inheritance disposition for a durable fork."""


@dataclass(frozen=True, slots=True)
class SessionForkResult:
    """Result of creating a forked transcript branch."""

    source_session_id: str
    session_id: str
    message_count: int
    cache_inheritance: ForkCacheInheritance
    session_ref: str | None = None
    reactivated_instruction_count: int = 0
    """Instruction re-activation rows the fork appended after the copied
    prefix; ``message_count`` counts them."""


@dataclass(frozen=True, slots=True)
class SessionTranscriptRewriteResult:
    """Result of committing a same-session transcript rewrite."""

    session_id: str = ""
    parent_revision: str = ""
    revision: str = ""
    message_count: int = 0
    commit: dict[str, Any] = field(default_factory=dict)


SystemPromptUpdateStatus = Literal["applied", "duplicate"]


@dataclass(frozen=True, slots=True)
class SystemPromptUpdateResult:
    """Result of explicitly replacing one durable system-prompt key."""

    session_id: str = ""
    key: str = ""
    version: int = 0
    message_index: int = 0
    status: SystemPromptUpdateStatus = "applied"
    transcript_revision: str = ""
    commit: dict[str, Any] | None = None


@dataclass(frozen=True, slots=True)
class InstructionRevisionRef:
    """Immutable application-owned instruction revision reference."""

    namespace: str
    key: str
    revision_id: str
    content_sha256: str


@dataclass(frozen=True, slots=True)
class InstructionActivationAbsent:
    """CAS expectation for the first activation of a key in this session."""

    kind: Literal["absent"] = "absent"


@dataclass(frozen=True, slots=True)
class InstructionActivationEffective:
    """CAS expectation naming the currently effective activation."""

    activation_id: str
    kind: Literal["effective"] = "effective"


InstructionActivationExpectation = (
    InstructionActivationAbsent | InstructionActivationEffective
)


@dataclass(frozen=True, slots=True)
class InstructionActivationRequest:
    """One immutable instruction revision transition."""

    revision: InstructionRevisionRef
    activation_id: str
    expectation: InstructionActivationExpectation
    body: str
    supersedes: str | None = None


@dataclass(frozen=True, slots=True)
class InstructionActivationIdentity:
    """Typed identity sealed onto a chronological System row."""

    activation_id: str
    revision: InstructionRevisionRef
    origin_session_id: str
    render_version: int
    supersedes: str | None = None


@dataclass(frozen=True, slots=True)
class InstructionActivationRecord:
    """Authoritative durable activation record."""

    session_id: str
    identity: InstructionActivationIdentity
    activation_ordinal: int
    projection_witness: "InstructionActivationProjectionWitness"


@dataclass(frozen=True, slots=True)
class InstructionActivationProjectionWitness:
    """Current transcript projection containing an activation row."""

    message_index: int
    transcript_revision: str


@dataclass(frozen=True, slots=True)
class InstructionActivationKeyState:
    """Canonical per-key state derived from the ordered transcript."""

    session_id: str
    namespace: str
    key: str
    requires_explicit_child_activation: bool
    next_expectation: InstructionActivationExpectation
    effective_origin_local: InstructionActivationRecord | None = None
    chronological_head: InstructionActivationRecord | None = None
    next_supersedes: str | None = None


InstructionActivationDisposition = Literal[
    "applied", "duplicate"
]


@dataclass(frozen=True, slots=True)
class InstructionActivationReceipt:
    """Receipt for a safe-boundary activation command."""

    record: InstructionActivationRecord
    disposition: InstructionActivationDisposition


@dataclass(frozen=True, slots=True)
class InstructionActivationReadPage:
    """Bounded page of durable activation records in transcript order."""

    session_id: str
    records: list[InstructionActivationRecord]
    key_state: InstructionActivationKeyState | None = None
    next_offset: int | None = None


@dataclass(frozen=True, slots=True)
class EventSourceIdentity:
    """Typed source identity for session or runtime event semantics."""

    type: str
    session_id: str | None = None
    runtime_id: str | None = None
    interaction_id: str | None = None
    source_id: str | None = None


@dataclass(frozen=True, slots=True)
class EventEnvelope:
    """Session or agent event with delivery metadata."""

    event_id: str
    source: EventSourceIdentity
    seq: int
    timestamp_ms: int
    payload: Event
    mob_id: str | None = None


@dataclass(frozen=True, slots=True)
class AttributedEvent:
    """Mob event annotated with the emitting member identity."""

    source: str
    role: str
    envelope: EventEnvelope
    source_fence_token: int | None = None


@dataclass(frozen=True, slots=True)
class Capability:
    """A runtime capability and its availability status."""

    id: str = ""
    description: str = ""
    status: str = ""

    @property
    def available(self) -> bool:
        """Whether this capability is available."""
        return self.status == "Available"
