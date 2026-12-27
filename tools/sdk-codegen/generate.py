#!/usr/bin/env python3
"""SDK code generator for Meerkat.

Reads schema artifacts from artifacts/schemas/ and generates typed client
code for Python and TypeScript SDKs.
"""

import argparse
import ast
import copy
import datetime as _dt
import json
import keyword
import re
import sys
from pathlib import Path
from typing import Any

# Python 3.10, the SDK's floor, has no typing.NotRequired/Required, and its
# typing.TypedDict ignores them; typing_extensions supplies all three there.
# Generated modules import `sys` before this block.
PYTHON_TYPED_DICT_IMPORTS = (
    "if sys.version_info >= (3, 11):\n"
    "    from typing import NotRequired, Required, TypedDict\n"
    "else:\n"
    "    from typing_extensions import NotRequired, Required, TypedDict\n"
)

# K20: catalog-named contract types adopted by the totalized RPC method
# catalog (config/get|set|patch, turn/interrupt, workgraph list/ready/events,
# initialize, skills/list). Schema-driven; the inventory-coverage ratchet
# fails closed when a catalog type is missing from these rosters.
K20_CATALOG_CONTRACT_TYPES = [
    "CallbackToolDefinition",
    "ConfigEnvelope",
    "ConfigPatchParams",
    "ConfigWriteResult",
    "InterruptResult",
    "ServerCapabilities",
    "SkillListResponse",
    "ToolsRegisterParams",
    "ToolsRegisterResult",
    "WorkEventsResult",
    "WorkItemsResult",
]

JOBS_RPC_CONTRACT_TYPES = [
    "JobsArtifactsParams",
    "JobsArtifactsResult",
    "JobsCancelParams",
    "JobsCancelResult",
    "JobsGetParams",
    "JobsGetResult",
    "JobsHealthResult",
    "JobsListParams",
    "JobsListResult",
    "JobsProgressParams",
    "JobsProgressResult",
    "JobsResultParams",
    "JobsResultResult",
    "JobsRetryParams",
    "JobsRetryResult",
    "JobsSubscribeParams",
    "JobsSubscribeResult",
    "JobsUnsubscribeParams",
    "JobsUnsubscribeResult",
    "MetaJobCancelAckParams",
    "MetaJobCheckpointParams",
    "MetaJobCompleteParams",
    "MetaJobFailParams",
    "MetaJobHeartbeatParams",
    "MetaJobMutationResult",
    "MetaJobProgressParams",
    "MonitorsStartParams",
    "MonitorsStartResult",
]

JOBS_RPC_CONTRACT_HELPER_TYPES = [
    "JobArtifactRef",
    "JobAttemptAuthority",
    "JobHealthSummary",
    "JobProgress",
    "JobRunner",
    "JobSummary",
]

JOBS_RPC_CONTRACT_ALIAS_TYPES = [
    "CallbackToolExecution",
    "JobDeliveryKind",
    "JobHealthCoverage",
    "JobHealthStatus",
    "JobIdempotencyScope",
    "JobPhase",
    "JobRestartClass",
    "JobTerminalResult",
    "MonitorOutputProtocol",
    "WireHandlingMode",
]

# Fields that carry a secret. Generated Python dataclasses keep them out of
# `repr`, so printing or logging a value never shows the secret.
PYTHON_REPR_HIDDEN_FIELDS = frozenset({"claim_token"})

MOB_RPC_CONTRACT_TYPES = [
    "MobIdParams",
    "MobMemberParams",
    "MobCreateParams",
    "MobCreateResult",
    # The quarantined row, listed before the list result that carries it;
    # its class vocabulary is an alias (MOB_RPC_CONTRACT_ALIAS_TYPES).
    "WireQuarantinedMob",
    "MobListResult",
    "WireMobLifecycleFailure",
    "MobStatusResult",
    "MobLifecycleParams",
    "WireMobDestroyMemberRefusal",
    "WireMobDestroyReport",
    "WireMobDestroyIncompleteData",
    "MobLifecycleResult",
    "MobSpawnParams",
    "MobSpawnResult",
    "MobSpawnSpecParams",
    "MobSpawnManyParams",
    "MobSpawnManyResult",
    "MobSpawnManyResultEntry",
    "MobSpawnManySpawnedResult",
    "MobSpawnManyFailedResult",
    "MobSpawnReceiptWire",
    "MobMemberListEntryWire",
    "WireMemberProgressSnapshot",
    "WireMemberCustodyDeferral",
    # A profile's member tool grant gate, listed before the tool config that
    # carries it.
    "WireGrantGatedTools",
    "WireMobToolConfig",
    "WireMobProfile",
    "WireMobRun",
    # Dependencies of `WireMobRunResultEnvelope.accounting`, listed before it
    # so the emitted rows exist by the time the envelope references them. The
    # attribution vocabulary is an alias, so it lives in
    # MOB_RPC_CONTRACT_ALIAS_TYPES instead.
    "WireMobRunMemberAccounting",
    "WireMobRunAccounting",
    "WireMobRunResultEnvelope",
    "WireMobRunStatus",
    "WireWorkGraphFlowWorkRef",
    "WireWorkGraphFlowExecutionBinding",
    "WirePeerConnectivity",
    "WirePeerConnectivitySnapshot",
    "WireUnreachablePeer",
    "WireMobError",
    "MobEnsureMemberParams",
    "MobEnsureMemberResult",
    "MobReconcileParams",
    "MobReconcileResult",
    "MobListMembersMatchingParams",
    "MobListMembersMatchingResult",
    # The row of `reporting_members`, listed before the two results that
    # carry it. `MobRetireResult` is the released result of `mob/retire`,
    # kept as it was released, and the one the method's contract names.
    # `MobRetireMemberResult` types the whole answer of the call (with
    # `reporting_members`); no contract entry names it, so this list is
    # what emits it into the generated types.
    "MobReportingMember",
    "MobRetireResult",
    "MobRetireMemberResult",
    # The release's request and the member that says why a keep was not
    # recorded, listed before the result that carries it. The answer's two
    # closed words are aliases (MOB_RPC_CONTRACT_ALIAS_TYPES).
    "MobReleaseMemberParams",
    "MobKeepNotRecorded",
    "MobReleaseMemberResult",
    "MobRespawnParams",
    "MobRespawnResult",
    "MobWireParams",
    "MobWireResult",
    "MobWireMembersBatchEdge",
    "MobWireMembersBatchParams",
    "MobWireMembersBatchResult",
    "MobUnwireParams",
    "MobUnwireResult",
    "MobMembersResult",
    "MobMemberToolDeclarationParams",
    "MobMemberToolDeclarationResult",
    "MobApplyMemberToolDeclarationParams",
    "MobApplyMemberToolDeclarationResult",
    "MobAdoptMemberIdentityDeclarationParams",
    "MobAdoptMemberIdentityDeclarationResult",
    "MobResolveIdentityConvergenceBlockParams",
    "MobResolveIdentityConvergenceBlockResult",
    "MobEventsParams",
    "MobEventsResult",
    "MobMemberSendParams",
    # The keyed member-send receipt, listed before the result that carries
    # it; its status union is an alias (MOB_RPC_CONTRACT_ALIAS_TYPES).
    "WireContinuationReceipt",
    # The unkeyed member-send admission, listed before the result that
    # carries it.
    "WireMemberInputAdmission",
    "MobMemberSendResult",
    "MobIngressInteractionParams",
    "MobIngressInteractionResult",
    "MobAppendSystemContextParams",
    "MobAppendSystemContextResult",
    "MobFlowsResult",
    "MobRunParams",
    "MobFlowRunParams",
    "MobFlowRunResult",
    "MobFlowStatusParams",
    "MobFlowStatusResult",
    "MobRunResultParams",
    "MobRunResult",
    "MobFlowCancelParams",
    "MobFlowCancelResult",
    "MobSpawnHelperParams",
    "MobForkHelperParams",
    "MobHelperResult",
    "MobForkMemberParams",
    "MobForkMemberResult",
    "MobForceCancelResult",
    "MobTurnStartParams",
    "MobMemberStatusResult",
    # The member inbox read (`mob/member_inbox`).
    "MobMemberInboxParams",
    "MobMemberInboxResult",
    "MobSnapshotResult",
    "MobDestroyResult",
    "SupervisorRotationReportWire",
    "MobRotateSupervisorResult",
    "MobRestoreRetryResult",
    "MobStandingResult",
    "WireMobStandingCounts",
    "WireMobStandingComposed",
    "MobClaimCallbackRouteParams",
    "MobClaimCallbackRouteResult",
    "MobSubmitWorkParams",
    "MobSubmitWorkResult",
    "MobConcludeObjectiveParams",
    "MobConcludeObjectiveResult",
    "MobCancelWorkParams",
    "MobCancelWorkResult",
    "MobCancelAllWorkParams",
    "MobCancelAllWorkResult",
    "MobWaitParams",
    "MobWaitMembersResult",
    "MobProfileCreateParams",
    "MobProfileNameParams",
    "MobProfileLookupResult",
    "MobProfileListResult",
    "MobProfileUpdateParams",
    "MobProfileDeleteParams",
    "MobProfileDeleteResult",
    "MobStreamOpenParams",
    "MobStreamOpenResult",
    "MobStreamCloseParams",
    "MobStreamCloseResult",
    "MobGrantScopesParams",
    "MobGrantScopesResult",
    "MobRevokeScopesParams",
    "MobRevokeScopesResult",
    "MobGrantsResult",
    # Phase 7 (DEC-P7A-1/W-A8): the multi-host console verb contracts.
    "MobMemberHistoryParams",
    "MobMemberHistoryResult",
    "MobMemberJobParams",
    "MobMemberJobResult",
    "WireMemberHistoryPageBody",
    "MobHostsResult",
    "MobHostStatus",
    "WireHostCapabilityFlags",
    "MobRouteInstallsResult",
    "WireRouteInstallObligation",
    "WireExternalRouteInstallObligation",
    "MobBindHostParams",
    "MobBindHostResult",
    "MobRevokeHostParams",
    "MobRevokeHostResult",
    "MobHardCancelParams",
    "MobHardCancelResult",
    "MobStopMemberRunParams",
    "MobStopMemberRunResult",
    "MobCompactMemberParams",
    "MobCompactMemberResult",
    "MobMemberLiveOpenParams",
    "MobMemberLiveChannelParams",
    "MobMemberLiveStatusParams",
    "MobMemberLiveControlParams",
]

COMMS_SESSION_STREAM_RPC_CONTRACT_TYPES = [
    "BridgeAck",
    "BridgeBindPayload",
    "BridgeBindResponse",
    "BridgeCapabilities",
    "BridgeDeliveryPayload",
    "BridgeDeliveryResponse",
    "BridgeDestroyResponse",
    "BridgeHardCancelPayload",
    "BridgeObservationResponse",
    "BridgePeerSpec",
    "BridgePeerWiringPayload",
    "BridgeRetireResponse",
    "BridgeSupervisorPayload",
    "CommsChecksumTokenParams",
    "CommsChecksumTokenResult",
    "CommsPeerLifecycleParams",
    "CommsPeersParams",
    "PeerAddress",
    "PeerCapabilitySet",
    "PeerDirectoryEntry",
    "CommsPeersResult",
    "SessionStreamOpenParams",
    "SessionStreamOpenResult",
    "SessionStreamCloseParams",
    "SessionStreamCloseResult",
]

COMMS_SESSION_STREAM_RPC_CONTRACT_ALIAS_TYPES = [
    "BlobId",
    "BridgeBootstrapToken",
    "BridgeCommand",
    "BridgeDeliveryOutcome",
    "BridgeDeliveryRejectionCause",
    "BridgeMemberRuntimeState",
    "BridgePeerConnectivity",
    "BridgeProtocolVersion",
    "BridgeRejectionCause",
    "BridgeReply",
    "ContentBlock",
    "ContentInput",
    "CommsSendParams",
    # The typed `delivery` on every peer `comms/send` receipt; emitted before
    # `CommsSendResult` so the receipt variants reference it by name.
    "PeerIngressTerminalOutcomeKind",
    "PeerDeliveryOutcome",
    "CommsSendResult",
    # Typed `error.data` of a failed `comms/send`, tagged on `code`.
    "CommsPeerUnreachableReason",
    "AdmissionDropReason",
    "CommsSendRequiredAction",
    # The closed wake refusal carried by `peer_wake_refused`, and the durable
    # hold one of its variants names. Both precede `CommsSendErrorData` so the
    # refusal is a named union in every SDK, never an open map.
    "DurableResumeHold",
    "PeerWakeRefusal",
    "CommsSendErrorData",
    "CommsChecksumTokenResultIntent",
    "CommsPeerRequestIntent",
    "CommsPeerRequestParams",
    "CommsPeerResponseResult",
    "HandlingMode",
    "PeerId",
    "PeerName",
    "PeerTransport",
    "PeerDirectorySource",
    "PeerSendability",
    # SenderContentTaint must precede SendTaintOverride: the generated Python
    # aliases evaluate in roster order and the override union references it.
    "SenderContentTaint",
    "SendTaintOverride",
]

# Schema-local types carried by the public supervisor bridge contracts. These
# must be promoted and emitted by name before the bridge aliases are rendered;
# otherwise refs in newly exposed command/delivery fields degrade to
# `Any`/`unknown` even though the Rust schema is fully typed.
BRIDGE_NESTED_CONTRACT_TYPES = [
    "BridgeHostCapabilityRequirements",
    "BridgeMemberIncarnation",
    "BridgeTurnCorrelation",
    "BridgeTurnDirective",
    "BridgeTurnOutcomeAck",
    "WireFlowFailureDetail",
    "BridgeTurnOutcomeRecord",
    "BridgeMobPeerOverlayHandoff",
]

BRIDGE_NESTED_ALIAS_TYPES = [
    "RunId",
    "OperationId",
    "BridgeEventCursor",
    "BridgeOutboundTaintTarget",
    "BridgeTrackedInputCancelOutcome",
    "LiveOpenTransport",
    "WireFlowTurnOutcome",
]

# Typed detail vocabulary used transitively by `BridgeRejectionCause`.
# `MemberBuildRejection` and `BridgeRejectionCause` are externally tagged
# unions; the generator emits named payload records for them below.
BRIDGE_REJECTION_NESTED_ALIAS_TYPES = [
    "AuthErrorKind",
    "ConnectionTargetErrorKind",
    "WireControlScope",
    "MemberBuildRejection",
    "ForkInstructionRefusalCause",
]

# Typed records carried by `BridgeRejectionCause` payloads.
BRIDGE_REJECTION_NESTED_CONTRACT_TYPES = [
    "ForkInstructionRefusal",
]

# Typed records carried by the canonical `SystemNoticeBlock` transcript union.
# Other notice `payload` slots are intentionally arbitrary JSON; only these
# schema-owned fields and their transitive vocabulary are promoted.
SYSTEM_NOTICE_NESTED_CONTRACT_TYPES = [
    "SystemNoticePeer",
    "DeferredCatalogDelta",
    "ToolConfigChangedPayload",
]

SYSTEM_NOTICE_NESTED_ALIAS_TYPES = [
    "ToolConfigChangeDomain",
    "ToolConfigChangeOperation",
    "ExternalToolDeltaPhase",
    "ConfinementRefusal",
    "McpAttachmentRestoreWireOutcome",
    "ToolConfigChangeStatus",
]

# Members a released generated Python dataclass gained after its release.
# A dataclass's fields are positional, and the generator emits the optional
# ones in the schema's name order: a member inserted there would move every
# later field of a caller that builds the type by position. The members
# named here are emitted after the released ones, in this order, so the
# released contract stays assignable. Each must be optional; append, never
# insert. The run fails on a name that is no generated dataclass, on a
# member its schema does not hold, and on a member that is required.
PYTHON_DATACLASS_LATER_FIELDS: dict[str, list[str]] = {
    "CreateScheduleRequest": [
        "expires_at_utc",
        "overdue",
        "read_at_wake",
        "condition",
        "successor",
    ],
    "Schedule": [
        "ended",
        "expires_at_utc",
        "overdue",
        "read_at_wake",
        "condition",
        "successor",
    ],
    "UpdateScheduleParams": [
        "expires_at_utc",
        "overdue",
        "read_at_wake",
        "condition",
        "successor",
    ],
    "WorkItemClaim": ["claim_revision"],
}

PUBLIC_RPC_CATALOG_OBJECT_TYPES = [
    "ActivateInstructionParams",
    "ApprovalDecideParams",
    "ApprovalGetParams",
    "ApprovalListParams",
    "ApprovalListResult",
    "ApprovalRecord",
    "ApprovalRequestParams",
    "ArchiveSessionParams",
    "ArtifactDownloadParams",
    "ArtifactDownloadResult",
    "ArtifactIdParams",
    "ArtifactListParams",
    "ArtifactListResult",
    "ArtifactRecord",
    "BindingIdParams",
    "BlobGetParams",
    "BlobPayload",
    "ConsentNoticeParams",
    "ConsentPresentationParams",
    "CreateProfileParams",
    "CreateScheduleRequest",
    "DeferredCreateResult",
    "DeviceCompleteParams",
    "DeviceStartParams",
    "EventsLatestCursorParams",
    "EventsLatestCursorResult",
    "EventsListSinceParams",
    "EventsListSinceResult",
    "EventsSnapshotParams",
    "EventsSnapshotResult",
    "ExportAtifParams",
    "ForkSessionAtParams",
    "ForkSessionReplaceParams",
    "HelpRequest",
    "HelpResponse",
    "InjectSystemContextParams",
    "InjectSystemContextResult",
    "InstructionActivationIdentity",
    "InstructionActivationReadPage",
    "InstructionActivationRecord",
    "InstructionActivationRequest",
    "InstructionActivationReceipt",
    "InstructionRevisionRef",
    "InterruptParams",
    "StopRunParams",
    "StopRunResult",
    "WireRunStopContributor",
    "CompactSessionParams",
    "CompactSessionResult",
    "ListSessionTranscriptRevisionsParams",
    "ListSessionsParams",
    "ListSessionsResult",
    "ProvisionApiKeyParams",
    "ReadInstructionActivationsParams",
    "ReadSessionHistoryParams",
    "ReadSessionParams",
    "ReadSessionTranscriptRevisionParams",
    "SessionInputStateParams",
    "SessionInputStateSelector",
    "SessionInputStateResult",
    "RecallInputParams",
    "RecallInputResult",
    "RealmIdParams",
    "RestoreSessionTranscriptRevisionParams",
    "RewriteSessionTranscriptParams",
    "RuntimeHostCapabilities",
    "RuntimeHostFeatureFlags",
    "RuntimeHostHealth",
    "RuntimeHostInfo",
    "Schedule",
    "ScheduleToolCallParams",
    "ScheduleToolsResult",
    "SessionForkResult",
    "SessionPeerResponseTerminalParams",
    "SystemPromptUpdateResult",
    "SessionTranscriptRewriteResult",
    "UpdateSystemPromptParams",
    "WireProvisionApiKeyResult",
    "WireSessionTranscriptRevision",
    "WireSessionTranscriptRevisionList",
    # Scoped tool grants (`tool_grants/*`). The records precede the params and
    # results that carry them, so those reference them by name.
    "WireToolGrant",
    "WireUnreadableToolGrant",
    "WireToolGrantAuditRow",
    "WireUnreadableToolGrantAuditRow",
    "WireToolGrantGateEntries",
    "WireToolGrantGateView",
    "WireMemberToolGrantGate",
    "GrantToolParams",
    "GrantToolResult",
    "RevokeToolGrantParams",
    "RevokeToolGrantResult",
    "ListToolGrantsParams",
    "ListToolGrantsResult",
    "ToolGrantAuditParams",
    "ToolGrantAuditResult",
    # Operator instructions (`session/*_instruction*`, `mob/*_instruction*`).
    # The records precede the params and results that carry them.
    "InstructionSetErrorData",
    "WireInstructionSlotView",
    "WireInstructionEffectiveSlot",
    "WireSessionInstructionSlot",
    "SetSessionInstructionParams",
    "RevokeSessionInstructionParams",
    "SessionInstructionStatusParams",
    "SessionInstructionWriteResult",
    "SessionInstructionStatusResult",
    "WireInstructionRecord",
    "WireMemberInstructionSlot",
    "WireMemberInstructionDelivery",
    "WireMemberInstructionStatus",
    "MobSetInstructionParams",
    "MobRevokeInstructionParams",
    "MobInstructionStatusParams",
    "MobInstructionWriteResult",
    "MobInstructionStatusResult",
    # The no-action record read (`session/no_action_record`). The record
    # precedes the result that carries it.
    "WireNoActionRecord",
    "SessionNoActionRecordParams",
    "SessionNoActionRecordResult",
    # Product guidance (`session/guidance_status`). The record precedes the
    # result that carries it.
    "WireSessionGuidance",
    "SessionGuidanceStatusParams",
    "SessionGuidanceStatusResult",
    # Durable decisions (`decision/*`). The records precede the params and
    # results that carry them.
    "WireCanonicalPart",
    "WirePresentationLink",
    "WirePresentationRecord",
    # One question's answer in a decision's typed answer. The alias that
    # names it (`WireDecisionAnswer`) is emitted before this roster, so it is
    # emitted with that alias (PUBLIC_RPC_CATALOG_ALIAS_OBJECT_DEPENDENCIES).
    "WireAskUserQuestionAnswer",
    "WireDecisionOutcome",
    "WireDecisionEffect",
    "WireDecision",
    "WireUnreadableDecision",
    "DecisionPresentationRequest",
    "DecisionListParams",
    "DecisionListResult",
    "DecisionGetParams",
    "DecisionResult",
    "DecisionRenderingParams",
    "DecisionRenderingResult",
    "DecisionPresentParams",
    "DecisionWithdrawParams",
    # The `decision/notice` a stdio connection writes its operator; its
    # presentation precedes it.
    "WireDecisionNoticePresentation",
    "WireDecisionNotice",
    # `tool_grants/request`: its result carries the decision that holds the
    # request, so it follows the decision records.
    "RequestToolGrantParams",
    "RequestToolGrantResult",
]

PUBLIC_RPC_CATALOG_ALIAS_TYPES = [
    "ConsentNoticeKind",
    "InstructionActivationDisposition",
    "InstructionActivationExpectation",
    "InstructionActivationId",
    "InstructionContentDigest",
    "InstructionKey",
    "InstructionNamespace",
    "InstructionRevisionId",
    "SessionExternalEventEnvelope",
    "SessionExternalEventParams",
    "WireRunStopReceipt",
    "WireRunStopCompletion",
    "WireInputTerminalOutcome",
    "WireCompactionRequestOutcome",
    "WireQueuedInputRecall",
    "WireDeviceCompleteResult",
    "AuthLogoutParams",
    "AuthStatusParams",
    "LoginCancelParams",
    "LoginCompleteParams",
    "LoginStartParams",
    "WireAuthLogoutResult",
    "WireAuthStatusResult",
    "WireLoginCancelled",
    # Scoped tool grant vocabulary. Every alias the audit event union names
    # precedes it: the generated Python aliases evaluate in roster order. The
    # request subject, target and scope are closed; the result ones are
    # tolerant.
    "ToolGrantSubjectRequest",
    "ToolGrantTargetRequest",
    "ToolGrantScopeRequest",
    "WireToolGrantSubject",
    "WireToolGrantTarget",
    "WireToolGrantIssuer",
    "WireToolGrantScope",
    "WireToolGrantStatus",
    "WireToolGrantExpiryDriver",
    "WireToolGrantRefusalKind",
    "WireToolGrantAuditEvent",
    "WireToolGrantApplies",
    # Operator-instruction vocabulary. The refusal codes, dispositions,
    # effects, entry kinds and state kinds are closed; the pending and block
    # reasons, the residency and the lowering are tolerant (their schemas
    # list the known values; the SDK parsers keep any other value). Every
    # alias a union names precedes it.
    "InstructionSetErrorCode",
    "InstructionEffect",
    "InstructionEntryKind",
    "WireInstructionPendingReason",
    "WireInstructionBlockReason",
    "WireInstructionResidency",
    "WireInstructionLowering",
    "WireSessionInstructionDisposition",
    "WireMobInstructionDisposition",
    "WireInstructionTarget",
    "WireInstructionSlotState",
    "WireInstructionTargetOwner",
    "WireMemberInstructionDeliveryState",
    "WireInstructionEffectiveRead",
    # Product-guidance vocabulary. All three are tolerant: their schemas list
    # the known values and the SDK parsers keep any other value.
    "WireGuidanceStatus",
    "WireGuidanceRoad",
    "WireGuidanceReason",
    # Durable decision vocabulary. The request audience is closed; the result
    # vocabularies are tolerant; the refusal and the error data are closed.
    "DecisionAudienceRequest",
    "WireDecisionPhase",
    "WireDecisionStage",
    "WireDecisionNoticeState",
    "WireDecisionNoticeEvent",
    "WireDecisionTier",
    "WireDecisionAssurance",
    "WireDecisionReviewVerdict",
    "WirePresentationAudience",
    # The typed answer a human decision's evidence can carry, and the answer
    # to one question in it: both tolerant, both before the evidence.
    "WireAskUserAnswer",
    "WireDecisionAnswer",
    "WireDecisionEvidence",
    "WireDecisionRefusal",
    "WireDecisionErrorData",
]

# Objects that an alias of PUBLIC_RPC_CATALOG_ALIAS_TYPES names. The aliases
# are emitted before the object roster, and an alias keeps a reference by
# name only to a type that is already emitted: one emitted later is widened
# to `Record<string, unknown>` / `dict[str, Any]`. Each object listed here
# is emitted just before its alias, after the aliases before it in the
# roster (which the object may name itself), so the alias names it. The
# object stays in PUBLIC_RPC_CATALOG_OBJECT_TYPES, where it is then skipped
# as already emitted.
PUBLIC_RPC_CATALOG_ALIAS_OBJECT_DEPENDENCIES = {
    # `WireDecisionAnswer::AskUser.answers` is a list of this object, which
    # names the alias `WireAskUserAnswer`.
    "WireDecisionAnswer": ["WireAskUserQuestionAnswer"],
}

# Request unions whose schemas live in the params roster rather than the wire
# roster: the auth ones are serde-untagged with flattened targets.
PARAMS_UNION_ALIAS_TYPES = {
    "AuthLogoutParams",
    "AuthStatusParams",
    "LoginCancelParams",
    "LoginCompleteParams",
    "LoginStartParams",
    "ToolGrantSubjectRequest",
    "ToolGrantTargetRequest",
    "ToolGrantScopeRequest",
    "DecisionAudienceRequest",
}

MCP_LIVE_CONTRACT_TYPES = [
    "McpAddParams",
    "McpRemoveParams",
    "McpReloadParams",
    "McpLiveOpResponse",
]

MCP_CONFIG_HELPER_TYPES = [
    "McpStdioConfig",
    "McpHttpConfig",
]

MCP_CONFIG_ALIAS_TYPES = [
    "McpHttpTransport",
]

WORKGRAPH_RPC_CONTRACT_TYPES = [
    "AttentionBindingRequest",
    "AttentionBindingResult",
    "AttentionListRequest",
    "AttentionListResult",
    "AttentionProjectionPolicy",
    "GoalStatusRequest",
    "GoalStatusResult",
    "ReadyWorkFilter",
    "WorkAttentionBinding",
    "WorkGraphEventFilter",
    "WorkGraphEventsResponse",
    "WorkGraphFeedPage",
    "WorkGraphIdParams",
    "WorkGraphItemsResponse",
    "WorkGraphSnapshot",
    "WorkGraphSnapshotFilter",
    "WorkItem",
    "WorkItemFilter",
    "WorkItemRef",
    # A work item answered with its targets beside its released members: the
    # released WorkItem above keeps the members it was released with.
    "WorkItemView",
    "WorkWaitNote",
    # Work orders: what a party reads of an order and the page the two
    # reads answer, their request shapes and the error data of a refused
    # call. The stored order record and its ledger entry have no wire form
    # and no generated type. These are not in the fail-closed parser closure
    # below: the SDKs read them with hand-written parsers (`work_orders.py`,
    # `work-orders.ts`) that hold the order's state and kind, a party's kind
    # and a refusal's code closed, and the ledger entry's kind tolerant.
    "WorkOrderErrorData",
    "WorkOrderFilter",
    "WorkOrderIdParams",
    "WorkOrderRead",
    "WorkOrdersResult",
    # Register history, fresh citation and keyed participant input.
    # Their request shapes, readback, receipt and error data of a
    # refused call. Like the order reads these are outside the fail-closed
    # parser closure: the SDKs read them with hand-written parsers
    # (`work_register.py`, `work-register.ts`).
    "WorkRegisterCitation",
    "WorkRegisterCiteParams",
    "WorkRegisterErrorData",
    "WorkRegisterInputParams",
    "WorkRegisterReadParams",
    "WorkRegisterReadback",
    "WorkWaitStatusPage",
    "WorkWaitStatusRequest",
    "WorkWaitStatusRow",
]

WORKGRAPH_RPC_CONTRACT_ALIAS_TYPES = [
    "AttentionDelegatedAuthority",
    "AttentionContinuityVerdict",
    "AttentionContinuityView",
    "AttentionLedgerEvidence",
    "AttentionWitnessView",
    "AttentionMarkedByView",
    "AttentionStartPass",
    "AttentionStartPassDecision",
    "AttentionStartPassNotRunReason",
    "AttentionTurnStarts",
    "AttentionWeighingRecordValue",
    "AttentionWeighingVerdictValue",
    "AttentionWeighingView",
    "GoalAttentionTarget",
    "WorkAttentionMode",
    "WorkAttentionStatus",
    "WorkAttentionTarget",
    "WorkCompletionPolicy",
    # The text ids a counterpart party of a work order holds.
    "WorkCounterpartPartyRef",
    "WorkEdgeKind",
    "WorkEvidenceKind",
    "WorkExchangeId",
    "WorkGraphEventKind",
    # Work order vocabularies. Closed in the SDKs: the state, the kind, the
    # party (by its kind) and the refusal a caller may see (by its code).
    # Tolerant: the ledger entry's kind (the SDK readers keep a kind outside
    # this list) and whether the other side has an offer yet (the SDK
    # readers read a value outside this list as `not_known`).
    "WireWorkOrderRefusal",
    "WorkOrderCarried",
    "WorkOrderDesignation",
    "WorkOrderEventKind",
    "WorkOrderKind",
    "WorkOrderParty",
    "WorkOrderRole",
    "WorkOrderStanding",
    "WorkOrderState",
    "WorkOwnerKind",
    "WorkStatus",
    # Responsibility register vocabularies. Closed in the SDKs: the refusal
    # a caller may see (by its code), a reader's and a participant's role,
    # and the states of a responsibility, a proposal and a ruling with the
    # ruling's verdict. Kept as the server sent them: where an actor's party
    # was bound from and the source of a decision grant (the SDK readers
    # keep a value outside these lists).
    "WireWorkRegisterRefusal",
    "WorkActorSource",
    "WorkGrantSource",
    "WorkParticipantRole",
    "WorkProposalState",
    "WorkRegisterRole",
    "WorkRegisterStep",
    "WorkAdmissionKey",
    "WorkResponsibilityState",
    "WorkRulingState",
    "WorkVerdict",
    "WorkDecisionStrength",
    "WorkDecisionCertainty",
    "WorkDecisionDuration",
    # The text ids and the scope the register's records name, so the fields
    # that hold them stay typed. The topic stands before the scope that
    # lists it: a Python alias is evaluated where it is assigned.
    "WorkDecisionTopic",
    "WorkDecisionScope",
    "WorkGrantRef",
    "WorkProposalId",
    "WorkResponsibilityId",
    "WorkRulingId",
    "WorkDecisionSubjectId",
    "WorkDecisionSubject",
    "WorkDecisionAuthority",
    "WorkRegisterInput",
    "WorkRegisterOutcome",
    "WorkWaitCondition",
    "WorkWaitEndedBy",
    "WorkWaitOn",
    "WorkWaitState",
    "WorkWaitWakeState",
]

# Status words of a read whose vocabularies may grow (their Rust enums are
# non-exhaustive): the SDK parsers keep a word they do not know, so one new
# word never fails a whole list call, and the generated type holds the known
# words beside any other string. Only these five, the words of a wait row;
# every other WorkGraph alias stays closed.
WORKGRAPH_TOLERANT_STATUS_WORD_TYPES = [
    "WorkWaitCondition",
    "WorkWaitEndedBy",
    "WorkWaitOn",
    "WorkWaitState",
    "WorkWaitWakeState",
]

WORKGRAPH_RPC_CONTRACT_HELPER_TYPES = [
    "AttentionReconciliationView",
    # A work order's proposed subject, which `WorkOrderRead.subject` names.
    "ProposedWorkItem",
    # The records a register readback names: the party that made an input,
    # the responsibility with its decider, participants and earlier tenures,
    # a proposal with its answers, a ruling as it is read with its grant and
    # exceptions, and a delegation.
    "WorkActorRecord",
    "WorkAdmission",
    "WorkDeciderBinding",
    "WorkDecisionIdentity",
    "WorkDecisionTerms",
    "WorkDecisionGrant",
    "WorkDecisionInterpretation",
    "WorkDelegationRead",
    "WorkEdge",
    "WorkEvidenceRef",
    "WorkGraphEvent",
    "WorkGraphEventRecord",
    # The seat a local party of a work order is pinned to.
    "WorkMemberSeat",
    "WorkOwnerKey",
    "WorkParticipant",
    "WorkProposal",
    "WorkProposalAnswer",
    "WorkRegisterReceipt",
    "WorkResponsibility",
    "WorkResponsibilityTenure",
    "WorkRuling",
    "WorkRulingException",
    "WorkRulingRead",
    "WorkRulingRevocation",
    "WorkRulingSpend",
]

MOB_RPC_CONTRACT_ALIAS_TYPES = [
    "Provider",
    "WireMemberRef",
    "WireMobBackendKind",
    "WireMobResumeOverrideField",
    "WireRuntimeBinding",
    "WireMemberLaunchMode",
    "WireForkContext",
    "WireToolAccessPolicy",
    "WireToolFilter",
    "WireMemberState",
    "WireMobMemberStatus",
    "WireMemberReloadRefusal",
    "WireMobRuntimeMode",
    # `kickoff_notices` of `mob/spawn` and of a `mob/spawn_many` spec.
    "WireMobKickoffNotices",
    "MobSpawnManyFailureCause",
    "MobSpawnManyResultStatus",
    "MobSpawnManyResultPayload",
    # The closed words of the `mob/release_member` answer.
    "MobReleaseOutcome",
    "MobKeepNotRecordedReason",
    "MobCollectionPolicyInput",
    "MobConditionExprInput",
    "MobDependencyModeInput",
    "MobDispatchModeInput",
    "MobFlowNodeFailurePolicyInput",
    "MobFlowNodeInput",
    "MobPolicyModeInput",
    "MobProfileBindingInput",
    "MobSkillSourceInput",
    "MobSpawnPolicyInput",
    "MobStepOutputFormatInput",
    "WireMobReconcileStage",
    # Phase 7 (DEC-P7A-1/W-A8): enum/newtype vocabulary referenced by the
    # multi-host console verb contracts. Aliases join
    # MOB_RPC_PROMOTED_SCHEMA_DEFS so struct fields keep named typed refs.
    "WireHostRef",
    "WireHostBindPhase",
    "WireProjectionProvenance",
    "WireReachability",
    "WireNonPortableResourceKind",
    # Typed reason a member-status read carries no observed preview; kept a
    # named alias so the handwritten SDK status parsers can type it.
    "WireMemberPreviewUnavailable",
    "WireMemberRegistrationHookCall",
    # The keyed member-send delivery status: a tagged union, so SDK clients
    # branch on `state`. An alias, not a contract type: the object emitter
    # would turn the union into an empty `{}` interface.
    "WireContinuationStatus",
    "WireMemberCustodyRestore",
    "WireMemberCustodyDeferralCause",
    # Why a persisted mob store is quarantined (a tolerant vocabulary) and
    # how a restore retry ended.
    "WireMobQuarantineClass",
    "WireMobRestoreRetryOutcome",
    # Where a mob stands (`mob/standing`): three vocabularies that may grow.
    "WireMobStanding",
    "WireMobStandingReason",
    "WireMobUnknownCause",
    # Why a job's cancel was requested (`mob/member_job`): a vocabulary that
    # may grow.
    "WireJobCancelCause",
    # The member inbox read (`mob/member_inbox`): three vocabularies that may
    # grow, who sent a row, how a hand-off left the queue, and the four
    # parts, each a union on `state` (observed, not observed with its cause,
    # hidden). Every alias a union names precedes it.
    "WireMemberInboxCompleteness",
    "WireMemberInboxUnreadCause",
    "WireMemberInboxItemKind",
    "WireMemberInboxSender",
    "WireMemberInboxDeliveredOutcome",
    "WireMemberInboxQueuedPart",
    "WireMemberInboxInputsPart",
    "WireMemberInboxDeliveredPart",
    "WireMemberInboxCountPart",
    "WireMobRunStatus",
    # Closed usage-attribution vocabulary on the run-result accounting block.
    # An alias, not a contract type: the object emitter would turn a
    # single-variant string enum into an empty `{}` interface.
    "WireMobRunUsageAttribution",
    "WireWorkExecutionLifecyclePhase",
    "WirePeerConnectivity",
    "WireHostBindingDescriptorKind",
    "BridgeLiveControlVerb",
    "BridgeLiveControlOutcome",
    "ApplicationToolPolicyBinding",
    "ToolCategoryOverride",
    "WireCallbackToolSetDeclaration",
    "WireMemberToolAccessConstraint",
    "WireMemberToolAccessDeclaration",
    "WireIdentityConvergenceMode",
    "WireIdentityAdoptionPrecondition",
    "WireDesiredSessionAuthorityPolicy",
    "WireDesiredExecution",
    "WireIdentityAdoptionOutcome",
    "WireIdentityConvergenceCondition",
    "WireIdentityReconcileDecision",
    "WireMemberToolCommitOutcome",
    "WireIdentityConvergenceResolutionOutcome",
    # Full transitive vocabulary of explicit member identity adoption. These
    # names are schema-local under the adoption request; keeping them named
    # prevents PortableProfile and provider overrides from degrading to
    # dangling references or opaque maps in generated SDKs.
    "BindingId",
    "ModelFallbackTrigger",
    "MeerkatSchema",
    "PortableMcpDecl",
    "PortableSystemPrompt",
    "ProfileId",
    "RealmId",
    "SchemaCompat",
    "SchemaFormat",
    "WireAnthropicCacheControlPolicy",
    "WireAnthropicCacheTtl",
    "WireAnthropicCompactionConfig",
    "WireAnthropicContextWindow",
    "WireAnthropicEffort",
    "WireAnthropicInferenceGeo",
    "WireAnthropicThinkingConfig",
    "WireGeminiThinkingLevel",
    "WireMobResumeOverrideField",
    "WireOpaqueJson",
    "WireOpenAiPromptCacheMode",
    "WireOpenAiPromptCacheRetention",
    "WireOpenAiPromptCacheTtl",
    "WireOpenAiReasoningContext",
    "WireOpenAiReasoningMode",
    "WireOpenAiTextVerbosity",
    "WireProviderTag",
    "WireReasoningEffort",
    "WireReasoningMode",
    "WireResolvedToolAccessPolicy",
    "WireToolAccessConstraint",
]

MOB_RPC_CONTRACT_HELPER_TYPES = [
    "AuthBindingRef",
    "ModelFallbackConfig",
    "ModelFallbackPolicy",
    "ModelFallbackTarget",
    "WireMobRuntimeConfig",
    "PublicTurnToolOverlay",
    "MobDefinitionInput",
    "MobBackendConfigInput",
    "MobEventRouterConfigInput",
    "MobExternalBackendConfigInput",
    "MobFlowSpecInput",
    "MobFlowStepInput",
    "MobFrameSpecInput",
    "MobLimitsSpecInput",
    "MobOrchestratorInput",
    "MobProfileInput",
    "MobRoleWiringRuleInput",
    "MobSupervisorSpecInput",
    "MobToolConfigInput",
    "MobTopologyRuleInput",
    "MobTopologySpecInput",
    "MobWiringRulesInput",
    "CustomModelConfig",
    "MobMemberSpecWire",
    "MobReconcileOptionsWire",
    "MobReconcileReportWire",
    "MobReconcileFailureWire",
    # Phase 7 (W-A8): the host-binding descriptor struct referenced by
    # `MobBindHostParams.descriptor`.
    "WireHostBindingDescriptor",
    # Control-scope RPC results embed this schema-local row. Keep the row a
    # named public SDK type instead of widening it to an opaque map.
    "WireGrantRecord",
    "WireMemberLifecycleCapabilities",
    "ToolCategoryOverrides",
    "WireDesiredLocalCallbackTool",
    "WireMemberToolDeclaration",
    "WireDesiredSessionTarget",
    "WireIdentityProfileMemberDeclaration",
    "WireDesiredIdentityEdge",
    "WireIdentityConvergenceStatus",
    "BudgetLimits",
    "Duration",
    "OutputSchema",
    "PortableProfile",
    "PortableToolConfig",
    "StructuredProviderExtension",
    "WireGeminiThinkingConfig",
    "WireOpenAiPromptCacheOptions",
    "WireProviderParamsOverride",
    # `MobStreamOpenParams.cursor`: the member stream resume position.
    "MobStreamCursor",
    # The rows and the per-sender counts of a `mob/member_inbox` answer:
    # schema-local `$defs` of the parts that carry them. An input's outcome
    # (`WireMemberInboxInputOutcome`) is left out on purpose: it is the
    # runtime's own open form, and an unpromoted `$defs` entry stays an open
    # map in the SDKs, which keeps every member it is sent with.
    "WireMemberInboxQueuedRow",
    "WireMemberInboxInputRow",
    "WireMemberInboxDeliveredRow",
    "WireMemberInboxSenderCounts",
]

# Item 6 / K20 pattern: the `skills/list` RPC result is catalog-typed
# (`SkillListResponse` -> `SkillEntry`), but the entry shape and its identity
# types only exist as schema-local `$defs`; promote and emit them so SDK
# codegen produces `skills: SkillEntry[]` / `list[SkillEntry]` instead of
# widening the entry rows to `Record<string, unknown>` / `dict[str, Any]`.
SKILL_LIST_RPC_CONTRACT_HELPER_TYPES = [
    "SkillEntry",
    "SkillKey",
    "SkillSourceProvenance",
]

SKILL_LIST_RPC_CONTRACT_ALIAS_TYPES = [
    "SkillName",
    "SkillScope",
    "SourceIdentityStatus",
    "SourceTransportKind",
    "SourceUuid",
]

# Canonical core principal vocabulary re-exported by the wire contracts.
# These are identity/policy inputs, not evidence of authenticated authority.
AUTH_PRINCIPAL_OBJECT_TYPES = [
    "PrincipalRef",
    "ActingOnBehalfOf",
    "AuthGrant",
]

AUTH_PRINCIPAL_ALIAS_TYPES = [
    "PrincipalId",
    "TrustDomainId",
    "PrincipalKind",
    "PrincipalQualification",
    "GrantScope",
    "GrantAction",
    "VisibilityClass",
]

# K8a: canonical typed tool identity. `ToolName` is a transparent string
# newtype on the wire; promote and alias it so `PublicTurnToolOverlay`
# (and the deferred-catalog delta event payloads) keep `string`-shaped SDK
# types instead of widening to `unknown[]` / `list[Any]`. `ToolChoice` (the
# `oneOf` entries of `PublicTurnToolOverlay.tool_choice_plan`) is promoted
# the same way so the plan is a typed union, not `unknown[]`.
TOOL_IDENTITY_ALIAS_TYPES = [
    "ToolName",
    "ToolChoice",
]

MOB_RPC_PROMOTED_SCHEMA_DEFS = frozenset(
    [
        # These public object contracts are also schema-local `$defs` when
        # nested by another result. Keep the promotion list explicit: the
        # public contract roster also contains enum/oneOf aliases, and routing
        # those through the object emitter would silently turn them into `{}`.
        # `WireHistoryRow` is a transparent alias to the canonical
        # `WireSessionMessage` union. It must be promoted even though it is
        # emitted later as an alias: otherwise the page emitter treats the
        # schema-local ref as private and widens `messages` to `Any`/`unknown`.
        "WireHistoryRow",
        # Connectivity is exposed by the public member-status projection.
        # Preserve both nested hops instead of widening Known.snapshot or its
        # unreachable peer rows to opaque object maps.
        "WirePeerConnectivitySnapshot",
        "WireUnreachablePeer",
        # The keyed member-send receipt is a schema-local `$defs` entry of
        # `MobMemberSendResult`; promoted so `continuation` stays typed.
        "WireContinuationReceipt",
        # Likewise the unkeyed member-send admission, so `admission` stays
        # typed.
        "WireMemberInputAdmission",
        # A `mob/list` row's failure: keep it typed instead of widening it to
        # an opaque object map.
        "WireMobLifecycleFailure",
        # A row of `reporting_members` in the `mob/retire` and
        # `mob/release_member` answers: keep the rows typed.
        "MobReportingMember",
        # The member of the `mob/release_member` answer that says why a
        # keep was not recorded: keep it typed.
        "MobKeepNotRecorded",
        # The four counts of a `mob/standing` answer: keep `counts` typed.
        "WireMobStandingCounts",
        # The mark of a composed `mob/standing` answer: keep `composed`
        # typed.
        "WireMobStandingComposed",
        *BRIDGE_NESTED_CONTRACT_TYPES,
        *BRIDGE_NESTED_ALIAS_TYPES,
        *BRIDGE_REJECTION_NESTED_ALIAS_TYPES,
        *BRIDGE_REJECTION_NESTED_CONTRACT_TYPES,
        *SYSTEM_NOTICE_NESTED_CONTRACT_TYPES,
        *SYSTEM_NOTICE_NESTED_ALIAS_TYPES,
        "WireMemberHistoryPageBody",
        "MobHostStatus",
        "WireHostCapabilityFlags",
        "WireRouteInstallObligation",
        "WireExternalRouteInstallObligation",
        # Run-result accounting: the block, its per-member rows, and the
        # attribution tag are schema-local `$defs` under
        # `WireMobRunResultEnvelope`. Without promotion the envelope's
        # `accounting` widens to `Record<string, unknown>` / `dict[str, Any]`,
        # so an SDK auditor cannot narrow the usage totals, the
        # `session_cumulative` attribution, or the per-member
        # `usage_unavailable` reasons. The attribution alias is promoted
        # through MOB_RPC_CONTRACT_ALIAS_TYPES below.
        "WireMobRunAccounting",
        "WireMobRunMemberAccounting",
        *MOB_RPC_CONTRACT_ALIAS_TYPES,
        *MOB_RPC_CONTRACT_HELPER_TYPES,
        "MobMemberListEntryWire",
        "MobSpawnReceiptWire",
        "MobSpawnSpecParams",
        "MobSpawnManyResultEntry",
        "MobSpawnManySpawnedResult",
        "MobSpawnManyFailedResult",
        "MobWireMembersBatchEdge",
        "SupervisorRotationReportWire",
        "WireContentBlock",
        "WireContentInput",
        "WireAuthBindingRef",
        "WireMobProfile",
        "WireGrantGatedTools",
        "WireMobToolConfig",
        "WireResolvedModelCapabilities",
        "PublicTurnToolOverlay",
    ]
)


class GeneratedNameCollision(RuntimeError):
    """A generated module would declare one name twice. Nothing is written."""


def _comment_above(lines: list[str], line_number: int, marker: str) -> str:
    """The comment block directly above a declaration, as one line."""

    above: list[str] = []
    index = line_number - 2
    while index >= 0 and lines[index].lstrip().startswith(marker):
        above.append(lines[index].lstrip()[len(marker):].strip())
        index -= 1
    return " ".join(reversed(above))


def _python_top_level_declarations(text: str) -> list[tuple[str, int]]:
    """Every top-level name a generated Python module binds, with its line."""

    declared: list[tuple[str, int]] = []
    for node in ast.parse(text).body:
        if isinstance(node, (ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            declared.append((node.name, node.lineno))
        elif isinstance(node, ast.Assign):
            declared.extend(
                (target.id, node.lineno)
                for target in node.targets
                if isinstance(target, ast.Name)
            )
        elif isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
            declared.append((node.target.id, node.lineno))
        elif isinstance(node, (ast.Import, ast.ImportFrom)):
            declared.extend(
                ((alias.asname or alias.name).split(".")[0], node.lineno)
                for alias in node.names
                if alias.name != "*"
            )
    return declared


_TS_EXPORT_DECLARATION = re.compile(
    r"^export\s+(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?"
    r"(interface|type|enum|class|const|let|var|function)\s+(\w+)",
    re.M,
)
# TypeScript keeps types and values apart: `export const X` beside
# `export type X` is one name in each space and is legal. A class and an enum
# are in both.
_TS_TYPE_SPACE = {"interface", "type", "enum", "class"}
_TS_VALUE_SPACE = {"const", "let", "var", "function", "enum", "class"}


def _typescript_exported_declarations(text: str) -> list[tuple[str, str, int]]:
    """Every exported identifier of a generated TypeScript module, as
    (space, name, line): once per declaration space it is declared in."""

    declared: list[tuple[str, str, int]] = []
    for match in _TS_EXPORT_DECLARATION.finditer(text):
        kind, name = match.group(1), match.group(2)
        line_number = text.count("\n", 0, match.start()) + 1
        if kind == "function":
            # An overload signature ends its line with `;`: only the
            # implementation declares the name.
            line_end = text.find("\n", match.start())
            line = text[match.start() : len(text) if line_end == -1 else line_end]
            if line.rstrip().endswith(";"):
                continue
        if kind in _TS_TYPE_SPACE:
            declared.append(("type", name, line_number))
        if kind in _TS_VALUE_SPACE:
            declared.append(("value", name, line_number))
    return declared


def _duplicate_declaration_errors(path: Path, text: str) -> list[str]:
    """One error per name a generated module would declare twice, naming
    every declaration of it: its line, its text and the comment above it
    (which carries the schema description the declaration was made from)."""

    lines = text.split("\n")
    by_name: dict[tuple[str, str], list[int]] = {}
    if path.suffix == ".py":
        marker = "#"
        for name, line_number in _python_top_level_declarations(text):
            by_name.setdefault(("name", name), []).append(line_number)
    elif path.suffix == ".ts":
        marker = "//"
        for space, name, line_number in _typescript_exported_declarations(text):
            by_name.setdefault((space, name), []).append(line_number)
    else:
        return []
    errors: list[str] = []
    for (space, name), line_numbers in sorted(by_name.items()):
        if len(line_numbers) < 2:
            continue
        where = "top-level name" if space == "name" else f"exported {space}"
        error = [f"{path.name} would declare the {where} `{name}` {len(line_numbers)} times:"]
        for line_number in line_numbers:
            error.append(f"  line {line_number}: {lines[line_number - 1].strip()}")
            comment = _comment_above(lines, line_number, marker)
            if comment:
                error.append(f"    declared under: {comment}")
        errors.append("\n".join(error))
    return errors


def _write_generated(path: Path, content: str) -> None:
    """Write one generated module, or refuse to when it would declare a name
    twice. TypeScript rejects such a module and Python lets the second
    declaration shadow the first without a word, so the generator fails
    closed: nothing is written for that module, and the run ends in an
    error that names both declarations. A tagged union's variant type is
    named `<Union><Variant>`, so a schema type of that same name is the
    usual cause: rename the schema type or the variant."""

    errors = _duplicate_declaration_errors(path, content)
    if errors:
        raise GeneratedNameCollision(
            "refusing to write "
            + str(path)
            + ": a generated name is declared twice\n"
            + "\n".join(errors)
            + "\nA tagged union's variant type is named <Union><Variant>: rename the"
            " schema type or the variant so that the two names differ."
        )
    path.write_text(content)


def load_schemas(artifacts_dir: Path) -> dict:
    """Load all schema artifacts."""
    schemas = {}
    for f in artifacts_dir.glob("*.json"):
        with open(f) as fh:
            schemas[f.stem] = json.load(fh)
    return schemas


def _resolve_schema_ref(root: dict[str, Any], ref: str) -> dict[str, Any]:
    if not ref.startswith("#/$defs/"):
        return {}
    name = ref.removeprefix("#/$defs/")
    defs = root.get("$defs", {})
    return defs.get(name, {})


def _resolve_schema_ref_name(ref: str) -> str | None:
    if not ref.startswith("#/$defs/"):
        return None
    return ref.removeprefix("#/$defs/")


def _lookup_named_schema(root: dict[str, Any], name: str) -> dict[str, Any]:
    schema = root.get(name)
    if isinstance(schema, dict):
        return schema
    defs = root.get("$defs", {})
    nested = defs.get(name)
    return nested if isinstance(nested, dict) else {}


def _python_identifier(name: str) -> str:
    return f"{name}_" if keyword.iskeyword(name) else name


def _pascal_case(name: str) -> str:
    return "".join(part.capitalize() for part in re.split(r"[^0-9A-Za-z]+", name) if part)


def _schema_root_with_local_defs(root_schema: dict[str, Any], schema: dict[str, Any]) -> dict[str, Any]:
    schema_root = dict(root_schema)
    schema_root["$defs"] = {
        **root_schema.get("$defs", {}),
        **(schema.get("$defs", {}) if isinstance(schema, dict) else {}),
    }
    return schema_root


SESSION_TRANSCRIPT_SCHEMA_ROOTS = {
    "TranscriptRewriteReason",
    "TranscriptRewriteSelection",
    "WireTranscriptReplacement",
}

PUBLIC_TRANSITIVE_SCHEMA_ROOTS = {
    "WireAssistantBlock",
    # Run-result accounting: its usage rows are the whole point of the block,
    # so promoting the block alone would leave `usage` / `usage_total` widened
    # to opaque maps. The closure keeps `WireMobRunMemberAccounting`,
    # `WireUsage`, and `Provider` named without a hand-copied roster.
    "WireMobRunAccounting",
    *SESSION_TRANSCRIPT_SCHEMA_ROOTS,
}


def _schema_root_with_nested_defs(root_schema: dict[str, Any]) -> dict[str, Any]:
    """Promote schema-local $defs into the lookup root.

    The Rust schema generator emits many realtime contract types as local
    `$defs` on request/result schemas. SDK generation still needs those names
    to remain authoritative public types instead of erasing them to maps.
    """
    schema_root = dict(root_schema)
    defs = dict(root_schema.get("$defs", {}))
    for schema_name, schema in root_schema.items():
        if not isinstance(schema, dict):
            continue
        local_defs = schema.get("$defs", {})
        if not isinstance(local_defs, dict):
            continue
        promoted = {name for name in local_defs if _promote_nested_schema_def(name)}
        # A public schema-local root is only useful when every named schema it
        # references remains named as well. Derive that transitive closure from
        # the artifact instead of maintaining a second hand-copied dependency
        # roster (which previously left fork replacements and their transcript
        # blocks widened to opaque maps).
        transitive_roots = promoted.intersection(PUBLIC_TRANSITIVE_SCHEMA_ROOTS)
        if schema_name in PUBLIC_TRANSITIVE_SCHEMA_ROOTS:
            transitive_roots.update(_schema_ref_names(schema).intersection(local_defs))
        promoted.update(_reachable_local_schema_defs(local_defs, transitive_roots))
        for name in sorted(promoted):
            defs[name] = local_defs[name]
    schema_root["$defs"] = defs
    schema_root["__promoted_defs"] = set(defs)
    return schema_root


def _promote_nested_schema_def(name: str) -> bool:
    return name.startswith("Realtime") or name in {
        # RuntimeHostCapabilities nests both public contracts locally even
        # though the generator emits them as named top-level SDK types. Keep
        # those refs named instead of widening them to opaque maps.
        "ContractVersion",
        "RuntimeHostFeatureFlags",
        "WireTrustedPeerIdentity",
        # G5: keep `tools/register`'s callback-tool entry typed inside the
        # public method params instead of widening the array entries to maps.
        "CallbackToolDefinition",
        "McpServerConfig",
        # CC5/CC6: promote the live-adapter wire mirrors so SDK codegen
        # references them by name from `LiveOpenResult` instead of inlining
        # the schema-local `$defs` as anonymous `dict[str, Any]` / `unknown`.
        "WireLiveChannelCapabilities",
        "WireLiveContinuityMode",
        # Keep `LiveOpenResult.advisories` entries named: an open vocabulary
        # (known values plus any string), so a reader keeps unknown advisories.
        "WireLiveOpenAdvisory",
        # G8 (P2): promote `WireLiveTransportBootstrap` so `LiveOpenResult.transport`
        # carries the typed discriminated-union shape into SDK codegen instead
        # of falling back to `Record<string, unknown>` / `dict[str, Any]`.
        "WireLiveTransportBootstrap",
        # G9 (P2): promote `WireLiveResponseModality` so
        # `LiveCommitInputParams.response_modality` carries the typed
        # `audio | text` discriminated union into SDK codegen.
        "WireLiveResponseModality",
        # Provider input latency telemetry on `LiveStatusResult`: keep the
        # reading and its reflected-clock anchor typed by name.
        "WireLiveProviderInputLatency",
        "WireLiveProviderInputLatencyReading",
        # R5-10: promote `LiveInputChunkWire` so `LiveSendInputParams.chunk`
        # carries the typed discriminated-union shape into SDK codegen instead
        # of falling back to opaque `dict[str, Any]` / `Record<string, unknown>`.
        "LiveInputChunkWire",
        # FIX-SDK-OBS: promote the live-adapter observation wire mirror and
        # its supporting payload mirrors so SDK codegen produces a typed
        # discriminated union (`WireLiveAdapterObservation`) rather than an
        # opaque blob. Without this, browser/Python SDK clients cannot
        # type-narrow on `assistant_audio_chunk` (R5-4 identity fields:
        # `item_id` / `response_id` / `content_index`) or the R5-9
        # `command_rejected` typed channel-survives error variant.
        "WireLiveAdapterObservation",
        # #1883: promote the typed failure `turn_failed.failure` carries, so
        # SDK clients route on `failure.status` by name instead of receiving
        # an opaque `dict[str, Any]` / `Record<string, unknown>`.
        "WireLiveResponseFailure",
        "WireLiveResponseFailureStatus",
        "WireLiveAdapterStatus",
        "WireLiveCloseReason",
        "WireLiveDegradationReason",
        # Media health: keep the verdict typed by name in `LiveMediaHealthResult`.
        "LiveMediaHealthVerdict",
        "WireLiveAdapterErrorCode",
        # R7-2 (P2): promote `WireLiveConfigRejectionReason` so the typed
        # `config_rejected.reason` discriminated-union shape lands in SDK
        # codegen as a named reference (typed union of the R5-2 / R6-4 / R6-5
        # variants) instead of being widened to `Record<string, unknown>` /
        # `dict[str, Any]`. The reason type is registered as a schema-local
        # `$defs` entry under `WireLiveAdapterErrorCode` and was previously
        # treated as a private nested type by the codegen, erasing its shape.
        "WireLiveConfigRejectionReason",
        # R7-1 (P2): promote `WireTranscriptSource` so the typed `source`
        # field on `WireAssistantBlock::Transcript`'s inline `data` shape
        # lands as a named reference. Without this, schema-local resolution
        # widens it to `Record<string, unknown>` and SDK consumers cannot
        # narrow on the typed `kind: "spoken" | "unknown"` lane provenance.
        "WireTranscriptSource",
        # Public transcript-edit roots carried by fork/rewrite requests. Their
        # range/message/content dependencies are promoted transitively by
        # `_schema_root_with_nested_defs` above.
        *SESSION_TRANSCRIPT_SCHEMA_ROOTS,
        # R8 (P2): promote `WireProvider` so `ChannelIdentitySwap.from_provider`
        # / `to_provider` carry the typed enum shape into SDK codegen instead
        # of being widened to `unknown` / `Any`.
        "WireProvider",
        # FIX-9: promote the live-config propagation report and every nested
        # type transitively reachable from it so `ConfigWriteResult.live_propagation`
        # carries the typed per-channel swap/refresh/close outcome into SDK codegen
        # instead of being erased to `Record<string, unknown>` / `dict[str, Any]`.
        # These are registered as schema-local `$defs` on `ConfigWriteResult`;
        # without promotion the codegen treats them as private nested types and
        # widens the field. The set is the exact transitive closure of refs from
        # `WireLiveConfigPropagationReport` (skip/swap/refresh/close failure rows
        # plus their `*Failure` / `*Reason` discriminated-union shapes).
        "WireLiveConfigPropagationReport",
        "WireLiveHotSwapSkip",
        "WireLiveHotSwapSkipReason",
        "WireLiveSwapFailure",
        "WireLiveRefreshFailure",
        "WireLiveChannelRefreshFailure",
        "WireLiveCloseFailure",
        "WireLiveChannelCloseFailure",
        *MCP_CONFIG_HELPER_TYPES,
        *MCP_CONFIG_ALIAS_TYPES,
        *MOB_RPC_PROMOTED_SCHEMA_DEFS,
        *SKILL_LIST_RPC_CONTRACT_HELPER_TYPES,
        *SKILL_LIST_RPC_CONTRACT_ALIAS_TYPES,
        *TOOL_IDENTITY_ALIAS_TYPES,
        *AUTH_PRINCIPAL_OBJECT_TYPES,
        *AUTH_PRINCIPAL_ALIAS_TYPES,
        *WORKGRAPH_RPC_CONTRACT_TYPES,
        *WORKGRAPH_RPC_CONTRACT_ALIAS_TYPES,
        *WORKGRAPH_RPC_CONTRACT_HELPER_TYPES,
        *COMMS_SESSION_STREAM_RPC_CONTRACT_TYPES,
        *COMMS_SESSION_STREAM_RPC_CONTRACT_ALIAS_TYPES,
        *JOBS_RPC_CONTRACT_TYPES,
        *JOBS_RPC_CONTRACT_HELPER_TYPES,
        *JOBS_RPC_CONTRACT_ALIAS_TYPES,
        # Run-fenced Stop: keep the receipt union, its contributor rows and
        # completion class named inside `StopRunResult` /
        # `MobStopMemberRunResult` instead of widening them to opaque maps.
        "WireRunStopReceipt",
        "WireRunStopContributor",
        "WireRunStopCompletion",
        "WireInputTerminalOutcome",
        "WireRuntimeState",
        # A compaction request's outcome stays named inside
        # `CompactSessionResult` / `MobCompactMemberResult`.
        "WireCompactionRequestOutcome",
        # The queued-input recall's typed answer stays a named union inside
        # `RecallInputResult`.
        "WireQueuedInputRecall",
    }


def _schema_ref_names(schema: Any) -> set[str]:
    """Return local `$defs` names referenced anywhere below *schema*."""

    names: set[str] = set()
    if isinstance(schema, dict):
        ref = schema.get("$ref")
        if isinstance(ref, str):
            ref_name = _resolve_schema_ref_name(ref)
            if ref_name is not None:
                names.add(ref_name)
        for value in schema.values():
            names.update(_schema_ref_names(value))
    elif isinstance(schema, list):
        for value in schema:
            names.update(_schema_ref_names(value))
    return names


def _reachable_local_schema_defs(
    local_defs: dict[str, Any],
    roots: set[str] | list[str] | tuple[str, ...],
) -> list[str]:
    """Return a deterministic dependency-first closure within local `$defs`."""

    ordered: list[str] = []
    visited: set[str] = set()
    visiting: set[str] = set()

    def visit(name: str) -> None:
        if name in visited or name not in local_defs:
            return
        if name in visiting:
            # JSON-schema recursion is legal. Forward annotations handle the
            # cycle; append the node when its first DFS frame unwinds.
            return
        visiting.add(name)
        for dependency in sorted(_schema_ref_names(local_defs[name])):
            visit(dependency)
        visiting.remove(name)
        visited.add(name)
        ordered.append(name)

    for root in sorted(roots):
        visit(root)
    return ordered


def _named_schema_dependency_order(
    root: dict[str, Any],
    roots: set[str] | list[str] | tuple[str, ...],
) -> list[str]:
    """Return dependency-first named schemas reachable from public roots."""

    named = {
        name: schema
        for name in {
            *root.keys(),
            *(
                root.get("$defs", {}).keys()
                if isinstance(root.get("$defs"), dict)
                else []
            ),
        }
        if isinstance((schema := _lookup_named_schema(root, name)), dict) and schema
    }
    return _reachable_local_schema_defs(named, roots)


def _is_plain_object_schema(schema: Any) -> bool:
    """Whether a named schema should emit as a record rather than an alias."""

    return (
        isinstance(schema, dict)
        and schema.get("type") == "object"
        and "oneOf" not in schema
        and "anyOf" not in schema
        and "$ref" not in schema
    )


def _runtime_state_result_root(wire_schema: dict[str, Any]) -> dict[str, Any]:
    root = dict(wire_schema)
    root["RuntimeStateResult"] = {
        "description": "Response payload for runtime-backed session status projections.",
        "properties": {
            "state": {
                "$ref": "#/$defs/WireRuntimeState",
            },
        },
        "required": ["state"],
        "title": "RuntimeStateResult",
        "type": "object",
    }
    return root


def _variant_type_prefix(name: str) -> str:
    return name.removesuffix("Request")


def _typed_dict_variant_name(
    alias_name: str,
    discriminator_value: str,
    *,
    discriminator: str | None = None,
    variant: dict[str, Any] | None = None,
    disambiguate: bool = False,
) -> str:
    name = f"{_variant_type_prefix(alias_name)}{_pascal_case(discriminator_value)}"
    if not disambiguate or discriminator is None or variant is None:
        return name
    properties = variant.get("properties", {})
    if not isinstance(properties, dict):
        return name
    for field_name, field_schema in properties.items():
        if field_name == discriminator or not isinstance(field_schema, dict):
            continue
        const = field_schema.get("const")
        if isinstance(const, str):
            name += _pascal_case(const)
    return name


def _is_inline_object_payload(field_schema: Any) -> bool:
    """Detect inline (anonymous) object-shaped variant payload schemas.

    Mirrors the TS `inline_objects=True` admission rule in
    `_typescript_type_from_schema`: the schema must be a JSON-Schema object
    with `properties` and NOT a `$ref`, NOT a discriminated union
    (`oneOf`/`anyOf`), and NOT a singleton `const`. This is the same shape
    that the TS path inlines as `{ field: type; ... }` instead of widening
    to `Record<string, unknown>`; the Python path promotes it to a named
    TypedDict to preserve `mypy`/`pyright` narrowing on variant payloads.
    """
    if not isinstance(field_schema, dict):
        return False
    if "$ref" in field_schema:
        return False
    if "oneOf" in field_schema or "anyOf" in field_schema:
        return False
    if "const" in field_schema:
        return False
    properties = field_schema.get("properties")
    if not isinstance(properties, dict) or not properties:
        return False
    schema_type = field_schema.get("type")
    if schema_type is not None and schema_type != "object":
        return False
    return True


def _const_variants(variants: list[Any]) -> list[Any] | None:
    values: list[Any] = []
    for variant in variants:
        if not isinstance(variant, dict) or "const" not in variant:
            return None
        value = variant["const"]
        if value not in values:
            values.append(value)
    return values


def _merge_ref_variant(root: dict[str, Any], variant: dict[str, Any]) -> dict[str, Any]:
    ref = variant.get("$ref")
    if not isinstance(ref, str):
        return variant
    base = _resolve_schema_ref(root, ref)
    if not base:
        ref_name = _resolve_schema_ref_name(ref)
        base = _lookup_named_schema(root, ref_name) if ref_name else {}
    if not isinstance(base, dict) or base.get("type") != "object":
        return variant

    merged = dict(base)
    merged["properties"] = {
        **(base.get("properties", {}) if isinstance(base.get("properties"), dict) else {}),
        **(variant.get("properties", {}) if isinstance(variant.get("properties"), dict) else {}),
    }
    required: list[str] = []
    for candidate in [base.get("required", []), variant.get("required", [])]:
        if isinstance(candidate, list):
            for field_name in candidate:
                if field_name not in required:
                    required.append(field_name)
    if required:
        merged["required"] = required
    merged["type"] = "object"
    return merged


def _merge_object_variant_schemas(
    base: dict[str, Any],
    overlay: dict[str, Any],
) -> dict[str, Any]:
    """Merge object-schema facts for serde-flatten/ref-overlay variants."""

    merged = {key: value for key, value in base.items() if key != "oneOf"}
    merged.update(
        {
            key: value
            for key, value in overlay.items()
            if key not in {"properties", "required", "$ref"}
        }
    )
    merged["properties"] = {
        **(
            base.get("properties", {})
            if isinstance(base.get("properties"), dict)
            else {}
        ),
        **(
            overlay.get("properties", {})
            if isinstance(overlay.get("properties"), dict)
            else {}
        ),
    }
    required: list[str] = []
    for candidate in (base.get("required", []), overlay.get("required", [])):
        if not isinstance(candidate, list):
            continue
        for field_name in candidate:
            if field_name not in required:
                required.append(field_name)
    if required:
        merged["required"] = required
    merged["type"] = "object"
    return merged


def _expand_flattened_object_variants(
    root: dict[str, Any],
    variant: dict[str, Any],
) -> list[dict[str, Any]]:
    """Expand an object variant containing a flattened nested `oneOf`.

    Schemars represents `#[serde(flatten)]` enum payloads as base object
    properties plus a sibling `oneOf`. SDK variants must form the Cartesian
    merge (for example image + inline/blob), otherwise source/data/blob_id/uri
    silently disappear from generated public types.
    """

    variant = _merge_ref_variant(root, variant)
    nested = variant.get("oneOf")
    base_properties = variant.get("properties")
    if not isinstance(nested, list) or not isinstance(base_properties, dict):
        return [variant]

    expanded: list[dict[str, Any]] = []
    for branch in nested:
        if not isinstance(branch, dict):
            return [variant]
        branch = _merge_ref_variant(root, branch)
        if branch.get("type") != "object" or not isinstance(
            branch.get("properties"), dict
        ):
            return [variant]
        merged = _merge_object_variant_schemas(variant, branch)
        expanded.extend(_expand_flattened_object_variants(root, merged))
    return expanded


UNTAGGED_UNION_DISCRIMINATOR = ""


def _untagged_object_variants(
    variants: list[dict[str, Any]],
    labels: list[str],
) -> tuple[str, list[tuple[str, dict[str, Any]]]] | None:
    """Name the arms of a serde-untagged union of disjoint objects.

    Untagged unions carry no shared const discriminator. When every arm is a
    named (`$ref`) object and no arm's required fields are all required by
    another arm (each pair of arms differs in a field one of them requires
    and the other does not), the arms are distinguishable and each becomes a
    variant named after its referenced type. The returned discriminator is
    `UNTAGGED_UNION_DISCRIMINATOR`; parser emitters refuse it rather than
    generate a discriminator switch.
    """
    if len(variants) < 2 or len(set(labels)) != len(labels) or not all(labels):
        return None
    required_sets = [set(variant.get("required", []) or []) for variant in variants]
    for index, required in enumerate(required_sets):
        for other_index, other in enumerate(required_sets):
            if other_index != index and required <= other:
                return None
    return (
        UNTAGGED_UNION_DISCRIMINATOR,
        [
            (_snake_case_type_name(_strip_wire_prefix(label)), variant)
            for label, variant in zip(labels, variants, strict=True)
        ],
    )


def _strip_wire_prefix(name: str) -> str:
    return name[len("Wire"):] if name.startswith("Wire") and len(name) > 4 else name


def _snake_case_type_name(name: str) -> str:
    return re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()


def _one_of_typed_dict_variants(
    root: dict[str, Any],
    schema: Any,
) -> tuple[str, list[tuple[str, dict[str, Any]]]] | None:
    if not isinstance(schema, dict) or not isinstance(schema.get("oneOf"), list):
        return None

    expanded_variants: list[dict[str, Any]] = []
    # Branch label per expanded variant: the `$ref` name of its oneOf arm.
    # Used only for untagged unions (no shared const discriminator).
    branch_labels: list[str] = []
    outer_object = {
        key: value for key, value in schema.items() if key not in {"oneOf", "$defs"}
    }
    merge_outer = (
        outer_object.get("type") == "object"
        and isinstance(outer_object.get("properties"), dict)
    )
    for variant in schema["oneOf"]:
        if not isinstance(variant, dict):
            return None
        label = (
            _resolve_schema_ref_name(str(variant["$ref"])) if "$ref" in variant else None
        )
        if merge_outer and label is not None:
            # Resolve a named arm before merging the flattened outer fields;
            # the merge itself drops `$ref`.
            variant = _merge_ref_variant(root, variant)
        if merge_outer:
            variant = _merge_object_variant_schemas(outer_object, variant)
        expanded = _expand_flattened_object_variants(root, variant)
        expanded_variants.extend(expanded)
        branch_labels.extend(
            [label or ""] if len(expanded) == 1 else [f"{label or ''}{i}" for i in range(len(expanded))]
        )

    const_fields_by_variant: list[dict[str, str]] = []
    for variant in expanded_variants:
        if variant.get("type") != "object":
            return None
        properties = variant.get("properties")
        if not isinstance(properties, dict):
            return None
        const_fields_by_variant.append(
            {
                field_name: field_schema["const"]
                for field_name, field_schema in properties.items()
                if isinstance(field_schema, dict)
                and isinstance(field_schema.get("const"), str)
            }
        )

    if not const_fields_by_variant:
        return None
    common_discriminators = set(const_fields_by_variant[0])
    for const_fields in const_fields_by_variant[1:]:
        common_discriminators.intersection_update(const_fields)
    if not common_discriminators:
        return _untagged_object_variants(expanded_variants, branch_labels)
    # Prefer the common const field that distinguishes the most arms. Stable
    # lexical tie-breaking keeps generation byte deterministic.
    discriminator = min(
        common_discriminators,
        key=lambda field_name: (
            -len({fields[field_name] for fields in const_fields_by_variant}),
            field_name,
        ),
    )
    variants = [
        (const_fields[discriminator], variant)
        for const_fields, variant in zip(
            const_fields_by_variant,
            expanded_variants,
            strict=True,
        )
    ]
    return (discriminator, variants)


def _one_of_external_tagged_variants(
    schema: Any,
) -> list[tuple[str, str, Any | None]] | None:
    """Return mixed unit/external-tag variants for a serde-style enum.

    Each result is ``(kind, tag, payload_schema)`` where ``kind`` is either
    ``"unit"`` for a string constant or ``"payload"`` for an externally
    tagged single-key object. This is deliberately separate from
    `_one_of_typed_dict_variants`, which handles internally tagged objects.
    """
    if not isinstance(schema, dict) or not isinstance(schema.get("oneOf"), list):
        return None

    variants: list[tuple[str, str, Any | None]] = []
    has_payload = False
    for variant in schema["oneOf"]:
        if not isinstance(variant, dict):
            return None
        const = variant.get("const")
        # Schemars may coalesce adjacent unit arms into one string `enum`
        # rather than emitting one `const` per arm. Expand that closed set so
        # mixed unit/payload enums keep every unit member in generated SDKs.
        if const is None:
            enum_values = variant.get("enum")
            if (
                isinstance(enum_values, list)
                and enum_values
                and all(isinstance(value, str) for value in enum_values)
            ):
                variants.extend(("unit", value, None) for value in enum_values)
                continue
        if isinstance(const, str):
            variants.append(("unit", const, None))
            continue
        if (
            variant.get("type") != "object"
            or variant.get("additionalProperties") is not False
        ):
            return None
        properties = variant.get("properties")
        required = variant.get("required")
        if (
            not isinstance(properties, dict)
            or len(properties) != 1
            or not isinstance(required, list)
        ):
            return None
        ((tag, payload_schema),) = properties.items()
        if tag not in required or not isinstance(payload_schema, dict):
            return None
        variants.append(("payload", tag, payload_schema))
        has_payload = True

    return variants if variants and has_payload else None


# ---------------------------------------------------------------------------
# K21 — inline-object promotion.
#
# `_python_type_from_schema` / `_typescript_type_from_schema` widen anonymous
# (inline) object schemas to `dict[str, Any]` / `Record<string, unknown>`.
# Promotion runs as a deterministic schema pre-pass over every emitted
# contract type: each inline object property is moved into a named `$defs`
# entry and replaced with a `$ref`, so both language emitters produce a real
# named type instead of an opaque map.
#
# Rules (all deterministic):
#   * object property  -> `{Parent}{PascalCase(prop)}`        (WorkItem.owner -> WorkItemOwner)
#   * array item       -> `{Parent}{SingularPascal(prop)}`    (WorkItem.external_refs -> WorkItemExternalRef)
#     where SingularPascal strips one trailing `s` (not `ss`) from the final word.
#   * dedupe by content: the canonical structural form (deep `$ref`
#     resolution, `description`/`title`/`$schema`/`$defs`/`examples`
#     stripped, keys sorted) is compared against every already-named contract
#     type and every previously minted promotion; an exact match reuses the
#     existing name instead of minting a twin.
#   * multi-variant unions (`oneOf`/`anyOf`) are never minted a new name —
#     they are replaced with a `$ref` only on an exact content match against
#     an existing named type, otherwise reported as skipped.
#   * recursion: promoted types are themselves scanned (BFS: a parent's
#     direct properties are named before its children recurse).
#   * name collisions (minted name already taken by different content) abort
#     generation.
# ---------------------------------------------------------------------------


def _singular_pascal_case(name: str) -> str:
    pascal = _pascal_case(name)
    if pascal.endswith("s") and not pascal.endswith("ss"):
        return pascal[:-1]
    return pascal


def _canonical_schema_form(root: dict[str, Any], schema: Any, stack: tuple[str, ...] = ()) -> Any:
    """Canonical structural form for content-based promotion dedupe."""
    if len(stack) > 32:
        return {"$depth": True}
    if isinstance(schema, dict):
        ref = schema.get("$ref")
        if isinstance(ref, str):
            name = _resolve_schema_ref_name(ref)
            if name and name in stack:
                return {"$cycle": name}
            target = _resolve_schema_ref(root, ref)
            if not target and name:
                target = _lookup_named_schema(root, name)
            if isinstance(target, dict) and target:
                base = _canonical_schema_form(root, target, stack + ((name,) if name else ()))
                extras = {
                    key: _canonical_schema_form(root, value, stack)
                    for key, value in schema.items()
                    if key not in ("$ref", "description", "title", "$schema", "$defs", "examples")
                }
                if extras and isinstance(base, dict):
                    base = {**base, **extras}
                return base
            return {"$unresolved": name or ref}
        return {
            key: _canonical_schema_form(root, value, stack)
            for key, value in schema.items()
            if key not in ("description", "title", "$schema", "$defs", "examples")
        }
    if isinstance(schema, list):
        return [_canonical_schema_form(root, value, stack) for value in schema]
    return schema


def _canonical_schema_key(root: dict[str, Any], schema: Any) -> str:
    return json.dumps(_canonical_schema_form(root, schema), sort_keys=True)


def _promote_inline_object_defs(
    root: dict[str, Any],
    parent_names: list[str],
    dedupe_candidate_names: list[str],
) -> dict[str, list[Any]]:
    """Promote inline object property schemas in `root` to named `$defs`.

    Mutates `root` in place; returns a report with `minted` (new type names
    in deterministic mint order), `deduped` (site -> reused name) and
    `skipped` (multi-variant union sites with no content match).
    """
    defs = root.setdefault("$defs", {})
    promoted = root.get("__promoted_defs")
    if not isinstance(promoted, set):
        promoted = set()
        root["__promoted_defs"] = promoted

    content_to_name: dict[str, str] = {}
    for candidate in sorted(set(dedupe_candidate_names)):
        schema = _lookup_named_schema(root, candidate)
        if isinstance(schema, dict) and schema:
            content_to_name.setdefault(_canonical_schema_key(root, schema), candidate)

    minted: list[str] = []
    deduped: list[tuple[str, str]] = []
    skipped: list[str] = []
    queue: list[str] = []

    def promote_target(target: dict[str, Any], site: str, prefer_name: str) -> dict[str, str]:
        key = _canonical_schema_key(root, target)
        existing = content_to_name.get(key)
        if existing is not None:
            deduped.append((site, existing))
            return {"$ref": f"#/$defs/{existing}"}
        clash = defs.get(prefer_name)
        if clash is None:
            top_level = root.get(prefer_name)
            clash = top_level if isinstance(top_level, dict) else None
        if isinstance(clash, dict):
            raise RuntimeError(
                "inline-object promotion name collision: "
                f"`{prefer_name}` (for {site}) already names a different schema"
            )
        defs[prefer_name] = target
        promoted.add(prefer_name)
        content_to_name[key] = prefer_name
        minted.append(prefer_name)
        queue.append(prefer_name)
        return {"$ref": f"#/$defs/{prefer_name}"}

    def rewrite_slot(holder: Any, slot: Any, prop_schema: Any, parent: str, prop: str) -> None:
        site = f"{parent}.{prop}"
        if isinstance(prop_schema, dict):
            for union_key in ("anyOf", "oneOf"):
                variants = prop_schema.get(union_key)
                if isinstance(variants, list) and variants:
                    non_null = [
                        index
                        for index, variant in enumerate(variants)
                        if not (isinstance(variant, dict) and variant.get("type") == "null")
                    ]
                    if len(non_null) == 1:
                        index = non_null[0]
                        rewrite_slot(variants, index, variants[index], parent, prop)
                        return
                    key = _canonical_schema_key(root, prop_schema)
                    existing = content_to_name.get(key)
                    if existing is not None:
                        holder[slot] = {"$ref": f"#/$defs/{existing}"}
                        deduped.append((site, existing))
                    else:
                        skipped.append(site)
                    return
        if _is_inline_object_payload(prop_schema):
            holder[slot] = promote_target(prop_schema, site, f"{parent}{_pascal_case(prop)}")
            return
        if isinstance(prop_schema, dict) and prop_schema.get("type") == "array":
            items = prop_schema.get("items")
            if _is_inline_object_payload(items):
                prop_schema["items"] = promote_target(
                    items, f"{site}[]", f"{parent}{_singular_pascal_case(prop)}"
                )

    for name in parent_names:
        schema = _lookup_named_schema(root, name)
        if not isinstance(schema, dict) or not schema:
            continue
        if name in root and name in defs and root[name] is not defs[name]:
            # Unify the top-level entry with any nested `$defs` copy so the
            # promotion rewrite is visible through both lookup paths.
            defs[name] = root[name]
        queue.append(name)

    seen: set[str] = set()
    while queue:
        parent = queue.pop(0)
        if parent in seen:
            continue
        seen.add(parent)
        schema = _lookup_named_schema(root, parent)
        properties = schema.get("properties") if isinstance(schema, dict) else None
        if not isinstance(properties, dict):
            continue
        for prop in list(properties):
            rewrite_slot(properties, prop, properties[prop], parent, prop)

    return {"minted": minted, "deduped": deduped, "skipped": skipped}


def _log_promotion_report(label: str, report: dict[str, list[Any]]) -> None:
    for name in report["minted"]:
        print(f"inline-object promotion [{label}]: minted {name}")
    for site, reused in report["deduped"]:
        print(f"inline-object promotion [{label}]: {site} deduped to {reused}")
    for site in report["skipped"]:
        print(
            f"inline-object promotion [{label}]: {site} skipped "
            "(multi-variant union with no content match)"
        )


def _build_contract_schema_roots(
    schemas: dict,
) -> tuple[dict[str, Any], dict[str, Any], dict[str, list[Any]], dict[str, list[Any]]]:
    """Shared promoted schema roots for the Python and TypeScript emitters.

    Both emitters must see byte-identical promotion results, so the pass is a
    pure function of the schema artifacts (called once per emitter, same
    output). The raw schema dicts are deep-copied first: the promotion pass
    rewrites property slots in place, and the loaded artifacts are shared
    between the per-language generator invocations.
    """
    params_schema = _schema_root_with_nested_defs(
        copy.deepcopy(schemas.get("params", {}))
    )
    wire_schema = _schema_root_with_nested_defs(
        copy.deepcopy(schemas.get("wire-types", {}))
    )
    runtime_host_schema = _schema_root_with_nested_defs(
        copy.deepcopy(schemas.get("runtime-host", {}))
    )
    for name, schema in runtime_host_schema.items():
        if name.startswith("__"):
            continue
        wire_schema.setdefault(name, schema)
    wire_schema["$defs"] = {
        **wire_schema.get("$defs", {}),
        **runtime_host_schema.get("$defs", {}),
    }
    wire_schema["__promoted_defs"] = {
        *wire_schema.get("__promoted_defs", set()),
        *runtime_host_schema.get("__promoted_defs", set()),
    }
    roster = _sdk_contract_type_roster()
    params_report = _promote_inline_object_defs(params_schema, roster, roster)
    wire_report = _promote_inline_object_defs(wire_schema, roster, roster)
    overlap = set(params_report["minted"]) & set(wire_report["minted"])
    if overlap:
        raise RuntimeError(
            f"inline-object promotion minted the same name from both schema roots: {sorted(overlap)}"
        )
    return params_schema, wire_schema, params_report, wire_report


def _sdk_contract_type_roster() -> list[str]:
    """Every schema-named contract type emitted by the SDK generators."""
    roster: list[str] = []
    for group in (
        AUTH_PRINCIPAL_OBJECT_TYPES,
        AUTH_PRINCIPAL_ALIAS_TYPES,
        K20_CATALOG_CONTRACT_TYPES,
        MCP_LIVE_CONTRACT_TYPES,
        MCP_CONFIG_HELPER_TYPES,
        MCP_CONFIG_ALIAS_TYPES,
        SKILL_LIST_RPC_CONTRACT_HELPER_TYPES,
        SKILL_LIST_RPC_CONTRACT_ALIAS_TYPES,
        MOB_RPC_CONTRACT_TYPES,
        MOB_RPC_CONTRACT_HELPER_TYPES,
        MOB_RPC_CONTRACT_ALIAS_TYPES,
        WORKGRAPH_RPC_CONTRACT_TYPES,
        WORKGRAPH_RPC_CONTRACT_HELPER_TYPES,
        WORKGRAPH_RPC_CONTRACT_ALIAS_TYPES,
        COMMS_SESSION_STREAM_RPC_CONTRACT_TYPES,
        COMMS_SESSION_STREAM_RPC_CONTRACT_ALIAS_TYPES,
        JOBS_RPC_CONTRACT_TYPES,
        JOBS_RPC_CONTRACT_HELPER_TYPES,
        JOBS_RPC_CONTRACT_ALIAS_TYPES,
        PUBLIC_RPC_CATALOG_OBJECT_TYPES,
        PUBLIC_RPC_CATALOG_ALIAS_TYPES,
    ):
        for name in group:
            if name not in roster:
                roster.append(name)
    return roster


# ---------------------------------------------------------------------------
# K21 — fail-closed workgraph read parsers.
#
# The generator already emits the workgraph read types; this block emits the
# matching parse guards so the SDK wrappers stop hand-rolling validation:
#   * Python: a `from_wire` classmethod on every struct type plus module-level
#     `parse_*` functions for tagged unions and closed string enums, raising
#     `MeerkatError("INVALID_RESPONSE", ...)` on missing/mistyped fields.
#   * TypeScript: `parseX(value: unknown): X` functions throwing
#     `MeerkatError` (the `parseInitResult` precedent in the web emission).
# No silent fallbacks: unknown union tags, missing required fields, and
# mistyped values always raise.
# ---------------------------------------------------------------------------

WORKGRAPH_PARSER_ROOT_TYPES = [
    "WorkItem",
    "WorkItemView",
    "WorkWaitNote",
    "WorkEdge",
    "WorkGraphEvent",
    "WorkGraphItemsResponse",
    "WorkGraphEventsResponse",
    "WorkGraphFeedPage",
    "WorkGraphSnapshot",
    "WorkItemsResult",
    "WorkEventsResult",
    "GoalStatusResult",
    "AttentionListResult",
    "WorkWaitStatusPage",
]

# Tagged unions of the WorkGraph reads whose tag vocabulary may grow: they are
# status answers of a read, and a later host may send a tag this SDK does not
# know. The parser of a union named here keeps an object with such a tag as
# it came (the tag must still be there and be a string) and parses a variant
# it knows as strictly as any other parser. A string vocabulary that may grow
# says so in its schema (the known words and any other string,
# `_open_string_vocabulary_values`) and needs no entry here.
WORKGRAPH_TOLERANT_UNION_TYPES = frozenset(
    {
        "AttentionContinuityView",
        "AttentionMarkedByView",
        "AttentionStartPass",
        "AttentionStartPassDecision",
        "AttentionWeighingView",
        "AttentionWitnessView",
    }
)


def _open_string_vocabulary_values(schema: Any) -> list[str] | None:
    """The known words of an open string vocabulary, or None for another shape.

    The open form lists the words this version knows and one more
    alternative, any string: a reader keeps a word it does not know.
    """
    if not isinstance(schema, dict):
        return None
    for key in ("anyOf", "oneOf"):
        variants = schema.get(key)
        if not isinstance(variants, list) or not variants:
            continue
        known: list[str] = []
        any_string = False
        for variant in variants:
            if not isinstance(variant, dict):
                return None
            if isinstance(variant.get("const"), str):
                known.append(variant["const"])
            elif variant.get("type") == "string" and isinstance(variant.get("enum"), list):
                if not all(isinstance(v, str) for v in variant["enum"]):
                    return None
                known.extend(variant["enum"])
            elif variant.get("type") == "string" and "const" not in variant:
                any_string = True
            else:
                return None
        return known if any_string else None
    return None


def _flat_string_enum_values(schema: Any) -> list[str] | None:
    if not isinstance(schema, dict):
        return None
    if schema.get("type") == "string" and isinstance(schema.get("enum"), list):
        values = schema["enum"]
        return list(values) if all(isinstance(v, str) for v in values) else None
    for key in ("oneOf", "anyOf"):
        variants = schema.get(key)
        if isinstance(variants, list) and variants:
            values: list[str] = []
            for variant in variants:
                if not isinstance(variant, dict):
                    return None
                if isinstance(variant.get("const"), str):
                    values.append(variant["const"])
                elif variant.get("type") == "string" and isinstance(variant.get("enum"), list):
                    if not all(isinstance(v, str) for v in variant["enum"]):
                        return None
                    values.extend(variant["enum"])
                else:
                    return None
            return values
    return None


def _classify_parser_schema(schema_root: dict[str, Any], schema: dict[str, Any]) -> str:
    if _one_of_typed_dict_variants(schema_root, schema) is not None:
        return "union"
    if _flat_string_enum_values(schema) is not None:
        return "enum"
    if isinstance(schema.get("properties"), dict):
        return "struct"
    raise KeyError(
        f"cannot emit a fail-closed parser for schema shape: {json.dumps(schema)[:200]}"
    )


def _ref_is_named(
    root: dict[str, Any], ref_name: str | None, resolved: Any, local_defs: set[str]
) -> bool:
    """Whether a reference needs its own generated parser function.

    Type generation may preserve a promoted scalar/array alias by name, but
    parser generation should validate those shapes inline. Only records,
    tagged unions, and closed enums need entries in the parser closure.
    """

    named_type = bool(
        ref_name
        and resolved
        and (
            ref_name not in local_defs or ref_name in root.get("__promoted_defs", set())
        )
    )
    if not named_type or not isinstance(resolved, dict):
        return False
    return bool(
        isinstance(resolved.get("properties"), dict)
        or _one_of_typed_dict_variants(root, resolved) is not None
        or _flat_string_enum_values(resolved) is not None
    )


def _named_refs(root: dict[str, Any], schema: Any, local_defs: set[str]) -> list[str]:
    found: list[str] = []
    seen_inline: set[str] = set()

    def walk(node: Any, depth: int) -> None:
        if depth > 48:
            raise KeyError("schema too deep for parser closure walk")
        if isinstance(node, dict):
            ref = node.get("$ref")
            if isinstance(ref, str):
                name = _resolve_schema_ref_name(ref)
                resolved = _resolve_schema_ref(root, ref)
                if not resolved and name:
                    resolved = _lookup_named_schema(root, name)
                if _ref_is_named(root, name, resolved, local_defs):
                    if name not in found:
                        found.append(name)  # type: ignore[arg-type]
                else:
                    key = name or ref
                    if key not in seen_inline:
                        seen_inline.add(key)
                        walk(resolved, depth + 1)
            for key, value in node.items():
                if key in ("$ref", "$defs"):
                    continue
                walk(value, depth + 1)
        elif isinstance(node, list):
            for value in node:
                walk(value, depth + 1)

    walk(schema, 0)
    return found


def _wire_parser_closure(root: dict[str, Any], root_types: list[str]) -> dict[str, str]:
    """Transitive closure of parser types: name -> {struct, union, enum}."""
    closure: dict[str, str] = {}
    queue = list(root_types)
    while queue:
        name = queue.pop(0)
        if name in closure:
            continue
        schema = _lookup_named_schema(root, name)
        if not isinstance(schema, dict) or not schema:
            raise KeyError(f"workgraph parser type `{name}` not found in schema root")
        local_defs = set(schema.get("$defs", {}).keys())
        schema_root = _schema_root_with_local_defs(root, schema)
        closure[name] = _classify_parser_schema(schema_root, schema)
        queue.extend(_named_refs(schema_root, schema, local_defs))
    return closure


def _py_parser_fn_name(name: str) -> str:
    return "parse_" + re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()


def _ts_parser_fn_name(name: str) -> str:
    return f"parse{name}"


def _schema_nullable(field_schema: Any) -> bool:
    if not isinstance(field_schema, dict):
        return False
    schema_type = field_schema.get("type")
    if isinstance(schema_type, list) and "null" in schema_type:
        return True
    for key in ("anyOf", "oneOf"):
        variants = field_schema.get(key)
        if isinstance(variants, list) and any(
            isinstance(v, dict) and v.get("type") == "null" for v in variants
        ):
            return True
    return False


_WIRE_VALUE_PLACEHOLDER = "\x00VALUE\x00"


def _py_wire_expr(
    root: dict[str, Any],
    field_schema: Any,
    value: str,
    ctx: str,
    local_defs: set[str],
    closure: dict[str, str],
    depth: int = 0,
) -> str:
    """Python parse expression for `value` under `field_schema` (fail-closed)."""
    if field_schema is True or (isinstance(field_schema, dict) and not field_schema):
        return value
    if not isinstance(field_schema, dict):
        raise KeyError(f"cannot emit fail-closed Python parser at {ctx}")
    for key in ("anyOf", "oneOf"):
        variants = field_schema.get(key)
        if isinstance(variants, list) and variants:
            non_null = [
                variant
                for variant in variants
                if not (isinstance(variant, dict) and variant.get("type") == "null")
            ]
            if len(non_null) == 1:
                return _py_wire_expr(root, non_null[0], value, ctx, local_defs, closure, depth)
            values = _flat_string_enum_values(field_schema)
            if values is not None:
                joined = ", ".join(repr(v) for v in values)
                return f"_expect_wire_enum({value}, ({joined},), {ctx!r})"
            if _open_string_vocabulary_values(field_schema) is not None:
                # A vocabulary that may grow: any string is kept as it came.
                return f"_expect_wire_str({value}, {ctx!r})"
            raise KeyError(f"cannot emit fail-closed Python parser for untagged union at {ctx}")
    if "$ref" in field_schema:
        ref = str(field_schema["$ref"])
        ref_name = _resolve_schema_ref_name(ref)
        resolved = _resolve_schema_ref(root, ref)
        if not resolved and ref_name:
            resolved = _lookup_named_schema(root, ref_name)
        if _ref_is_named(root, ref_name, resolved, local_defs):
            kind = closure.get(ref_name or "")
            if kind == "struct":
                return f"{ref_name}.from_wire({value})"
            if kind in ("union", "enum"):
                return f"{_py_parser_fn_name(ref_name or '')}({value})"
            raise KeyError(f"parser closure is missing referenced type `{ref_name}` at {ctx}")
        return _py_wire_expr(root, resolved, value, ctx, local_defs, closure, depth)
    if "const" in field_schema:
        return f"_expect_wire_const({value}, {field_schema['const']!r}, {ctx!r})"
    schema_type = field_schema.get("type")
    if isinstance(schema_type, list):
        non_null = [t for t in schema_type if t != "null"]
        schema_type = non_null[0] if non_null else None
    match schema_type:
        case "string":
            if isinstance(field_schema.get("enum"), list):
                joined = ", ".join(repr(v) for v in field_schema["enum"])
                return f"_expect_wire_enum({value}, ({joined},), {ctx!r})"
            return f"_expect_wire_str({value}, {ctx!r})"
        case "boolean":
            return f"_expect_wire_bool({value}, {ctx!r})"
        case "integer":
            return f"_expect_wire_int({value}, {ctx!r})"
        case "number":
            return f"_expect_wire_number({value}, {ctx!r})"
        case "array":
            var = f"_item{depth or ''}"
            inner = _py_wire_expr(
                root, field_schema.get("items"), var, f"{ctx}[]", local_defs, closure, depth + 1
            )
            if inner == var:
                return f"list(_expect_wire_list({value}, {ctx!r}))"
            return f"[{inner} for {var} in _expect_wire_list({value}, {ctx!r})]"
        case "object":
            properties = field_schema.get("properties")
            additional = field_schema.get("additionalProperties", True)
            if isinstance(additional, dict) and not properties:
                key_var = f"_key{depth or ''}"
                value_var = f"_value{depth or ''}"
                inner = _py_wire_expr(
                    root, additional, value_var, f"{ctx}{{}}", local_defs, closure, depth + 1
                )
                if inner != value_var:
                    return (
                        f"{{{key_var}: {inner} for {key_var}, {value_var} "
                        f"in _expect_wire_object({value}, {ctx!r}).items()}}"
                    )
            return f"_expect_wire_object({value}, {ctx!r})"
        case _:
            raise KeyError(f"cannot emit fail-closed Python parser for schema at {ctx}")


def _python_from_wire_method(
    name: str,
    schema_root: dict[str, Any],
    properties: dict[str, Any],
    required: set[str],
    local_defs: set[str],
    closure: dict[str, str],
) -> str:
    lines = [
        "    @classmethod",
        f'    def from_wire(cls, value: Any) -> "{name}":',
        '        """Fail-closed wire parser (K21): raises MeerkatError',
        "        (INVALID_RESPONSE) on missing or mistyped fields.",
        '        """',
        f"        data = _expect_wire_object(value, {name!r})",
        "        return cls(",
    ]
    for field_name, field_schema in properties.items():
        py_name = _python_identifier(field_name)
        ctx = f"{name}.{field_name}"
        expr = _py_wire_expr(
            schema_root, field_schema, _WIRE_VALUE_PLACEHOLDER, ctx, local_defs, closure
        )
        nullable = _schema_nullable(field_schema)
        if field_name in required and not nullable:
            source = f"_require_wire_field(data, {field_name!r}, {name!r})"
            if expr == _WIRE_VALUE_PLACEHOLDER:
                lines.append(f"            {py_name}={source},")
            else:
                lines.append(f"            {py_name}={expr.replace(_WIRE_VALUE_PLACEHOLDER, source)},")
        else:
            if expr == _WIRE_VALUE_PLACEHOLDER:
                lines.append(f"            {py_name}=data.get({field_name!r}),")
            else:
                inner = expr.replace(_WIRE_VALUE_PLACEHOLDER, f"data[{field_name!r}]")
                lines.append(
                    f"            {py_name}=({inner} if data.get({field_name!r}) is not None else None),"
                )
    lines.append("        )")
    return "\n".join(lines) + "\n"


def _python_alias_parsers(
    root: dict[str, Any],
    closure: dict[str, str],
) -> str:
    blocks: list[str] = []
    for name, kind in closure.items():
        if kind == "struct":
            continue
        schema = _lookup_named_schema(root, name)
        local_defs = set(schema.get("$defs", {}).keys())
        schema_root = _schema_root_with_local_defs(root, schema)
        fn = _py_parser_fn_name(name)
        if kind == "enum" and name in WORKGRAPH_TOLERANT_STATUS_WORD_TYPES:
            blocks.append(
                f'def {fn}(value: Any) -> "{name}":\n'
                f'    """Wire parser for {name}, a status word: a word this version does\n'
                f'    not know is kept as it is; a value that is no string is refused."""\n'
                f"    return _expect_wire_str(value, {name!r})\n"
            )
            continue
        if kind == "enum":
            values = _flat_string_enum_values(schema) or []
            joined = ", ".join(repr(v) for v in values)
            blocks.append(
                f'def {fn}(value: Any) -> "{name}":\n'
                f'    """Fail-closed wire parser for {name} (K21)."""\n'
                f"    return _expect_wire_enum(value, ({joined},), {name!r})\n"
            )
            continue
        typed = _one_of_typed_dict_variants(schema_root, schema)
        if typed is None or typed[0] == UNTAGGED_UNION_DISCRIMINATOR:
            raise KeyError(f"cannot emit fail-closed Python parser for union `{name}`")
        discriminator, variants = typed
        tolerant = name in WORKGRAPH_TOLERANT_UNION_TYPES
        lines = [
            f'def {fn}(value: Any) -> "{name}":',
            (
                f'    """Wire parser for {name} (K21): a variant this SDK knows is parsed\n'
                f"    fail-closed; an object whose `{discriminator}` it does not know is kept as it came.\n"
                '    """'
                if tolerant
                else f'    """Fail-closed wire parser for {name} (K21)."""'
            ),
            f"    data = _expect_wire_object(value, {name!r})",
            (
                f"    tag = _expect_wire_str(_require_wire_field(data, {discriminator!r}, {name!r}), "
                f"{(name + '.' + discriminator)!r})"
            ),
        ]
        for discriminator_value, variant in variants:
            variant_props = variant.get("properties", {})
            variant_required = set(variant.get("required", []))
            variant_defs = set(variant.get("$defs", {}).keys()) | local_defs
            lines.append(f"    if tag == {discriminator_value!r}:")
            lines.append(
                f"        parsed_{discriminator_value}: dict[str, Any] = {{{discriminator!r}: {discriminator_value!r}}}"
            )
            for field_name, field_schema in variant_props.items():
                if field_name == discriminator:
                    continue
                ctx = f"{name}.{discriminator_value}.{field_name}"
                expr = _py_wire_expr(
                    schema_root, field_schema, _WIRE_VALUE_PLACEHOLDER, ctx, variant_defs, closure
                )
                nullable = _schema_nullable(field_schema)
                if field_name in variant_required and not nullable:
                    source = f"_require_wire_field(data, {field_name!r}, {name!r})"
                    value_expr = source if expr == _WIRE_VALUE_PLACEHOLDER else expr.replace(
                        _WIRE_VALUE_PLACEHOLDER, source
                    )
                    lines.append(
                        f"        parsed_{discriminator_value}[{field_name!r}] = {value_expr}"
                    )
                else:
                    inner = (
                        f"data[{field_name!r}]"
                        if expr == _WIRE_VALUE_PLACEHOLDER
                        else expr.replace(_WIRE_VALUE_PLACEHOLDER, f"data[{field_name!r}]")
                    )
                    lines.append(f"        if data.get({field_name!r}) is not None:")
                    lines.append(
                        f"            parsed_{discriminator_value}[{field_name!r}] = {inner}"
                    )
            lines.append(f"        return parsed_{discriminator_value}")
        if tolerant:
            lines.append(f"    # A `{discriminator}` this SDK does not know: kept as it came.")
            lines.append("    return dict(data)")
        else:
            lines.append(
                f"    raise _wire_parse_error({name!r}, f\"unknown `{discriminator}` value `{{tag}}`\")"
            )
        blocks.append("\n".join(lines) + "\n")
    return "\n\n".join(blocks)


_PYTHON_WIRE_PARSE_PRELUDE = '''

def _wire_parse_error(context: str, message: str) -> MeerkatError:
    """INVALID_RESPONSE error for the generated fail-closed wire parsers (K21)."""
    return MeerkatError("INVALID_RESPONSE", f"invalid {context}: {message}")


def _expect_wire_object(value: Any, context: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise _wire_parse_error(context, "expected object")
    return value


def _require_wire_field(data: dict[str, Any], key: str, context: str) -> Any:
    if data.get(key) is None:
        raise _wire_parse_error(context, f"missing required field `{key}`")
    return data[key]


def _expect_wire_str(value: Any, context: str) -> str:
    if not isinstance(value, str):
        raise _wire_parse_error(context, "expected string")
    return value


def _expect_wire_bool(value: Any, context: str) -> bool:
    if not isinstance(value, bool):
        raise _wire_parse_error(context, "expected boolean")
    return value


def _expect_wire_int(value: Any, context: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise _wire_parse_error(context, "expected integer")
    return value


def _expect_wire_number(value: Any, context: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise _wire_parse_error(context, "expected number")
    return float(value)


def _expect_wire_list(value: Any, context: str) -> list[Any]:
    if not isinstance(value, list):
        raise _wire_parse_error(context, "expected array")
    return value


def _expect_wire_enum(value: Any, values: tuple[str, ...], context: str) -> Any:
    if not isinstance(value, str) or value not in values:
        raise _wire_parse_error(context, f"expected one of {list(values)}")
    return value


def _expect_wire_const(value: Any, expected: Any, context: str) -> Any:
    if value != expected:
        raise _wire_parse_error(context, f"expected constant `{expected}`")
    return value

'''


def _ts_wire_expr(
    root: dict[str, Any],
    field_schema: Any,
    value: str,
    ctx: str,
    local_defs: set[str],
    closure: dict[str, str],
    depth: int = 0,
) -> str:
    """TypeScript parse expression for `value` under `field_schema`."""
    if field_schema is True or (isinstance(field_schema, dict) and not field_schema):
        return value
    if not isinstance(field_schema, dict):
        raise KeyError(f"cannot emit fail-closed TypeScript parser at {ctx}")
    for key in ("anyOf", "oneOf"):
        variants = field_schema.get(key)
        if isinstance(variants, list) and variants:
            non_null = [
                variant
                for variant in variants
                if not (isinstance(variant, dict) and variant.get("type") == "null")
            ]
            if len(non_null) == 1:
                return _ts_wire_expr(root, non_null[0], value, ctx, local_defs, closure, depth)
            values = _flat_string_enum_values(field_schema)
            if values is not None:
                joined = ", ".join(json.dumps(v) for v in values)
                cast = " | ".join(json.dumps(v) for v in values)
                return f"expectWireEnum({value}, [{joined}], {json.dumps(ctx)}) as {cast}"
            if _open_string_vocabulary_values(field_schema) is not None:
                # A vocabulary that may grow: any string is kept as it came.
                return f"expectWireString({value}, {json.dumps(ctx)})"
            raise KeyError(f"cannot emit fail-closed TypeScript parser for untagged union at {ctx}")
    if "$ref" in field_schema:
        ref = str(field_schema["$ref"])
        ref_name = _resolve_schema_ref_name(ref)
        resolved = _resolve_schema_ref(root, ref)
        if not resolved and ref_name:
            resolved = _lookup_named_schema(root, ref_name)
        if _ref_is_named(root, ref_name, resolved, local_defs):
            if closure.get(ref_name or "") is None:
                raise KeyError(f"parser closure is missing referenced type `{ref_name}` at {ctx}")
            return f"{_ts_parser_fn_name(ref_name or '')}({value})"
        return _ts_wire_expr(root, resolved, value, ctx, local_defs, closure, depth)
    if "const" in field_schema:
        literal = json.dumps(field_schema["const"])
        return f"expectWireConst({value}, {literal}, {json.dumps(ctx)}) as {literal}"
    schema_type = field_schema.get("type")
    if isinstance(schema_type, list):
        non_null = [t for t in schema_type if t != "null"]
        schema_type = non_null[0] if non_null else None
    match schema_type:
        case "string":
            if isinstance(field_schema.get("enum"), list):
                joined = ", ".join(json.dumps(v) for v in field_schema["enum"])
                cast = " | ".join(json.dumps(v) for v in field_schema["enum"])
                return f"expectWireEnum({value}, [{joined}], {json.dumps(ctx)}) as {cast}"
            return f"expectWireString({value}, {json.dumps(ctx)})"
        case "boolean":
            return f"expectWireBoolean({value}, {json.dumps(ctx)})"
        case "integer":
            return f"expectWireInteger({value}, {json.dumps(ctx)})"
        case "number":
            return f"expectWireNumber({value}, {json.dumps(ctx)})"
        case "array":
            var = f"entry{depth or ''}"
            inner = _ts_wire_expr(
                root, field_schema.get("items"), var, f"{ctx}[]", local_defs, closure, depth + 1
            )
            if inner == var:
                return f"expectWireArray({value}, {json.dumps(ctx)})"
            return f"expectWireArray({value}, {json.dumps(ctx)}).map(({var}) => {inner})"
        case "object":
            properties = field_schema.get("properties")
            additional = field_schema.get("additionalProperties", True)
            if isinstance(additional, dict) and not properties:
                value_var = f"mapValue{depth or ''}"
                inner = _ts_wire_expr(
                    root, additional, value_var, f"{ctx}{{}}", local_defs, closure, depth + 1
                )
                if inner != value_var:
                    return (
                        f"Object.fromEntries(Object.entries(expectWireObject({value}, "
                        f"{json.dumps(ctx)})).map(([mapKey{depth or ''}, {value_var}]) => "
                        f"[mapKey{depth or ''}, {inner}]))"
                    )
            return f"expectWireObject({value}, {json.dumps(ctx)})"
        case _:
            raise KeyError(f"cannot emit fail-closed TypeScript parser for schema at {ctx}")


def _typescript_struct_parser(
    name: str,
    schema_root: dict[str, Any],
    schema: dict[str, Any],
    closure: dict[str, str],
) -> str:
    properties = schema.get("properties", {})
    required = set(schema.get("required", []))
    local_defs = set(schema.get("$defs", {}).keys())
    lines = [
        f"/** Fail-closed wire parser for {name} (K21): throws MeerkatError(INVALID_RESPONSE). */",
        f"export function {_ts_parser_fn_name(name)}(value: unknown): {name} {{",
        f"  const data = expectWireObject(value, {json.dumps(name)});",
        "  return {",
    ]
    for field_name, field_schema in properties.items():
        ctx = f"{name}.{field_name}"
        expr = _ts_wire_expr(
            schema_root, field_schema, _WIRE_VALUE_PLACEHOLDER, ctx, local_defs, closure
        )
        nullable = _schema_nullable(field_schema)
        accessor = f"data[{json.dumps(field_name)}]"
        if field_name in required and not nullable:
            source = f"requireWireField(data, {json.dumps(field_name)}, {json.dumps(name)})"
            value_expr = source if expr == _WIRE_VALUE_PLACEHOLDER else expr.replace(
                _WIRE_VALUE_PLACEHOLDER, source
            )
            lines.append(f"    {field_name}: {value_expr},")
        else:
            inner = (
                accessor
                if expr == _WIRE_VALUE_PLACEHOLDER
                else expr.replace(_WIRE_VALUE_PLACEHOLDER, accessor)
            )
            lines.append(
                f"    ...({accessor} === undefined || {accessor} === null"
                f" ? {{}} : {{ {field_name}: {inner} }}),"
            )
    lines.append("  };")
    lines.append("}")
    return "\n".join(lines) + "\n"


def _typescript_alias_parser(
    name: str,
    kind: str,
    schema_root: dict[str, Any],
    schema: dict[str, Any],
    closure: dict[str, str],
) -> str:
    fn = _ts_parser_fn_name(name)
    if kind == "enum" and name in WORKGRAPH_TOLERANT_STATUS_WORD_TYPES:
        return (
            f"/** Wire parser for {name}, a status word: a word this version does not know is kept as it is; a value that is no string throws MeerkatError(INVALID_RESPONSE). */\n"
            f"export function {fn}(value: unknown): {name} {{\n"
            f"  return expectWireString(value, {json.dumps(name)});\n"
            "}\n"
        )
    if kind == "enum":
        values = _flat_string_enum_values(schema) or []
        joined = ", ".join(json.dumps(v) for v in values)
        return (
            f"/** Fail-closed wire parser for {name} (K21): throws MeerkatError(INVALID_RESPONSE). */\n"
            f"export function {fn}(value: unknown): {name} {{\n"
            f"  return expectWireEnum(value, [{joined}], {json.dumps(name)}) as {name};\n"
            "}\n"
        )
    local_defs = set(schema.get("$defs", {}).keys())
    typed = _one_of_typed_dict_variants(schema_root, schema)
    if typed is None or typed[0] == UNTAGGED_UNION_DISCRIMINATOR:
        raise KeyError(f"cannot emit fail-closed TypeScript parser for union `{name}`")
    discriminator, variants = typed
    tolerant = name in WORKGRAPH_TOLERANT_UNION_TYPES
    lines = [
        (
            f"/** Wire parser for {name} (K21): a variant this SDK knows is parsed fail-closed"
            f" (MeerkatError(INVALID_RESPONSE)); an object whose `{discriminator}` it does not"
            " know is kept as it came. */"
            if tolerant
            else f"/** Fail-closed wire parser for {name} (K21): throws MeerkatError(INVALID_RESPONSE). */"
        ),
        f"export function {fn}(value: unknown): {name} {{",
        f"  const data = expectWireObject(value, {json.dumps(name)});",
        (
            f"  const tag = expectWireString(requireWireField(data, {json.dumps(discriminator)}, "
            f"{json.dumps(name)}), {json.dumps(name + '.' + discriminator)});"
        ),
        "  switch (tag) {",
    ]
    for discriminator_value, variant in variants:
        variant_props = variant.get("properties", {})
        variant_required = set(variant.get("required", []))
        variant_defs = set(variant.get("$defs", {}).keys()) | local_defs
        lines.append(f"    case {json.dumps(discriminator_value)}:")
        lines.append("      return {")
        lines.append(f"        {discriminator}: {json.dumps(discriminator_value)},")
        for field_name, field_schema in variant_props.items():
            if field_name == discriminator:
                continue
            ctx = f"{name}.{discriminator_value}.{field_name}"
            expr = _ts_wire_expr(
                schema_root, field_schema, _WIRE_VALUE_PLACEHOLDER, ctx, variant_defs, closure
            )
            nullable = _schema_nullable(field_schema)
            accessor = f"data[{json.dumps(field_name)}]"
            if field_name in variant_required and not nullable:
                source = (
                    f"requireWireField(data, {json.dumps(field_name)}, {json.dumps(name)})"
                )
                value_expr = source if expr == _WIRE_VALUE_PLACEHOLDER else expr.replace(
                    _WIRE_VALUE_PLACEHOLDER, source
                )
                lines.append(f"        {field_name}: {value_expr},")
            else:
                inner = (
                    accessor
                    if expr == _WIRE_VALUE_PLACEHOLDER
                    else expr.replace(_WIRE_VALUE_PLACEHOLDER, accessor)
                )
                lines.append(
                    f"        ...({accessor} === undefined || {accessor} === null"
                    f" ? {{}} : {{ {field_name}: {inner} }}),"
                )
        lines.append("      };")
    lines.append("    default:")
    if tolerant:
        lines.append(f"      // A `{discriminator}` this SDK does not know: kept as it came.")
        lines.append(f"      return data as unknown as {name};")
    else:
        lines.append(
            f"      throw wireParseError({json.dumps(name)}, "
            f"`unknown \\`{discriminator}\\` value \\`${{tag}}\\``);"
        )
    lines.append("  }")
    lines.append("}")
    return "\n".join(lines) + "\n"


_TYPESCRIPT_WIRE_PARSE_PRELUDE = """
// K21 — shared fail-closed wire parsing helpers (generated; not exported).
function wireParseError(context: string, message: string): MeerkatError {
  return new MeerkatError("INVALID_RESPONSE", `invalid ${context}: ${message}`);
}

function expectWireObject(value: unknown, context: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw wireParseError(context, "expected object");
  }
  return value as Record<string, unknown>;
}

function requireWireField(
  data: Record<string, unknown>,
  key: string,
  context: string,
): unknown {
  const value = data[key];
  if (value === undefined || value === null) {
    throw wireParseError(context, `missing required field \\`${key}\\``);
  }
  return value;
}

function expectWireString(value: unknown, context: string): string {
  if (typeof value !== "string") {
    throw wireParseError(context, "expected string");
  }
  return value;
}

function expectWireBoolean(value: unknown, context: string): boolean {
  if (typeof value !== "boolean") {
    throw wireParseError(context, "expected boolean");
  }
  return value;
}

function expectWireInteger(value: unknown, context: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value)) {
    throw wireParseError(context, "expected safe integer");
  }
  return value;
}

function expectWireNumber(value: unknown, context: string): number {
  if (typeof value !== "number" || Number.isNaN(value)) {
    throw wireParseError(context, "expected number");
  }
  return value;
}

function expectWireArray(value: unknown, context: string): unknown[] {
  if (!Array.isArray(value)) {
    throw wireParseError(context, "expected array");
  }
  return value;
}

function expectWireEnum(
  value: unknown,
  values: readonly string[],
  context: string,
): string {
  if (typeof value !== "string" || !values.includes(value)) {
    throw wireParseError(context, `expected one of ${values.join(", ")}`);
  }
  return value;
}

function expectWireConst(value: unknown, expected: unknown, context: string): unknown {
  if (value !== expected) {
    throw wireParseError(context, `expected constant \\`${String(expected)}\\``);
  }
  return value;
}
"""


def _python_type_from_schema(
    root: dict[str, Any],
    field_schema: Any,
    local_defs: set[str] | None = None,
) -> tuple[str, bool]:
    """Return ``(python_type, optional_by_shape)``.

    JSON ``null`` is a value, not property absence. It is therefore rendered
    into ``python_type`` as ``Optional[...]`` while the boolean is reserved
    for malformed/unknown shapes that still need the historical optional
    fallback. Field emitters decide ``Required``/``NotRequired`` exclusively
    from the schema's ``required`` inventory.
    """

    def nullable(inner: str, allows_null: bool) -> str:
        if not allows_null or inner == "None" or inner.startswith("Optional["):
            return inner
        if "None" in {part.strip() for part in inner.split("|")}:
            return inner
        return f"Optional[{inner}]"

    if field_schema is True:
        return ("Any", False)
    if field_schema is False or not isinstance(field_schema, dict):
        return ("Any", True)
    for key in ("anyOf", "oneOf"):
        variants = field_schema.get(key)
        if isinstance(variants, list) and variants:
            non_null = [
                variant
                for variant in variants
                if not (isinstance(variant, dict) and variant.get("type") == "null")
            ]
            allows_null = len(non_null) != len(variants)
            if not non_null:
                return ("None", False)
            if len(non_null) == 1:
                inner_type, inner_optional = _python_type_from_schema(
                    root, non_null[0], local_defs
                )
                return (nullable(inner_type, allows_null), inner_optional)
            const_values = _const_variants(non_null)
            if const_values is not None:
                values = ", ".join(repr(value) for value in const_values)
                return (nullable(f"Literal[{values}]", allows_null), False)
            variant_types: list[str] = []
            optional_by_shape = False
            for variant in non_null:
                inner_type, inner_optional = _python_type_from_schema(
                    root, variant, local_defs
                )
                optional_by_shape = optional_by_shape or inner_optional
                if inner_type not in variant_types:
                    variant_types.append(inner_type)
            if variant_types:
                return (
                    nullable(" | ".join(variant_types), allows_null),
                    optional_by_shape,
                )
    if "$ref" in field_schema:
        ref_name = _resolve_schema_ref_name(str(field_schema["$ref"]))
        resolved = _resolve_schema_ref(root, str(field_schema["$ref"]))
        if not resolved and ref_name:
            resolved = _lookup_named_schema(root, ref_name)
        if (
            ref_name
            and resolved
            and (
                ref_name not in (local_defs or set())
                or ref_name in root.get("__promoted_defs", set())
            )
        ):
            return (ref_name, False)
        return _python_type_from_schema(root, resolved, local_defs)

    if "const" in field_schema:
        return (f"Literal[{field_schema['const']!r}]", False)

    schema_type = field_schema.get("type")
    allows_null = False
    if isinstance(schema_type, list):
        allows_null = "null" in schema_type
        non_null = [t for t in schema_type if t != "null"]
        if not non_null:
            return ("None", False)
        if len(non_null) > 1:
            variant_types: list[str] = []
            optional_by_shape = False
            for candidate in non_null:
                candidate_schema = dict(field_schema)
                candidate_schema["type"] = candidate
                inner_type, inner_optional = _python_type_from_schema(
                    root, candidate_schema, local_defs
                )
                optional_by_shape = optional_by_shape or inner_optional
                if inner_type not in variant_types:
                    variant_types.append(inner_type)
            return (
                nullable(" | ".join(variant_types), allows_null),
                optional_by_shape,
            )
        schema_type = non_null[0]

    match schema_type:
        case "string":
            if "enum" in field_schema and isinstance(field_schema["enum"], list):
                values = ", ".join([repr(v) for v in field_schema["enum"]])
                return (nullable(f"Literal[{values}]", allows_null), False)
            return (nullable("str", allows_null), False)
        case "boolean":
            return (nullable("bool", allows_null), False)
        case "integer":
            return (nullable("int", allows_null), False)
        case "number":
            return (nullable("float", allows_null), False)
        case "array":
            item_schema = field_schema.get("items")
            item_type, _ = _python_type_from_schema(root, item_schema, local_defs)
            if item_type == "Any":
                return (nullable("list[Any]", allows_null), False)
            return (nullable(f"list[{item_type}]", allows_null), False)
        case "object":
            properties = field_schema.get("properties")
            additional = field_schema.get("additionalProperties", True)
            if isinstance(additional, dict) and not properties:
                value_type, _ = _python_type_from_schema(root, additional, local_defs)
                return (nullable(f"dict[str, {value_type}]", allows_null), False)
            if (
                isinstance(properties, dict)
                and len(properties) == 1
                and additional is False
            ):
                ((_, value_schema),) = properties.items()
                value_type, _ = _python_type_from_schema(root, value_schema)
                return (nullable(f"dict[str, {value_type}]", allows_null), False)
            return (nullable("dict[str, Any]", allows_null), False)
        case _:
            return (nullable("Any", allows_null), False)


def _typescript_type_from_schema(
    root: dict[str, Any],
    field_schema: Any,
    local_defs: set[str] | None = None,
    *,
    inline_objects: bool = False,
) -> tuple[str, bool]:
    """Return ``(typescript_type, optional_by_shape)``.

    Explicit JSON ``null`` is retained in ``typescript_type`` as a union arm;
    it never makes the containing property optional. Property absence remains
    owned by the schema's ``required`` inventory.

    When `inline_objects` is True, anonymous JSON-schema objects that declare
    `properties` are emitted as inline structural TypeScript object types
    (`{ field: type; ... }`) rather than widened to `Record<string, unknown>`.
    This preserves typed-narrowing for discriminated-union variant payloads
    whose `data` shape is described inline in the schema (e.g. R7-1
    `AssistantBlock::Transcript`'s `{ text, source, meta }`). The flag does
    NOT propagate recursively — only the immediate level is inlined; nested
    anonymous objects keep the existing widening behavior to bound the
    blast radius.
    """

    def nullable(inner: str, allows_null: bool) -> str:
        if not allows_null or "null" in {part.strip() for part in inner.split("|")}:
            return inner
        return f"{inner} | null"

    if field_schema is True:
        return ("unknown", False)
    if field_schema is False or not isinstance(field_schema, dict):
        return ("unknown", True)
    for key in ("anyOf", "oneOf"):
        variants = field_schema.get(key)
        if isinstance(variants, list) and variants:
            non_null = [
                variant
                for variant in variants
                if not (isinstance(variant, dict) and variant.get("type") == "null")
            ]
            allows_null = len(non_null) != len(variants)
            if not non_null:
                return ("null", False)
            if len(non_null) == 1:
                inner_type, inner_optional = _typescript_type_from_schema(
                    root, non_null[0], local_defs
                )
                return (nullable(inner_type, allows_null), inner_optional)
            const_values = _const_variants(non_null)
            if const_values is not None:
                values = " | ".join(json.dumps(value) for value in const_values)
                return (nullable(values, allows_null), False)
            variant_types: list[str] = []
            optional_by_shape = False
            for variant in non_null:
                inner_type, inner_optional = _typescript_type_from_schema(
                    root, variant, local_defs
                )
                optional_by_shape = optional_by_shape or inner_optional
                if inner_type not in variant_types:
                    variant_types.append(inner_type)
            if variant_types:
                return (
                    nullable(" | ".join(variant_types), allows_null),
                    optional_by_shape,
                )
    if "$ref" in field_schema:
        ref_name = _resolve_schema_ref_name(str(field_schema["$ref"]))
        resolved = _resolve_schema_ref(root, str(field_schema["$ref"]))
        if not resolved and ref_name:
            resolved = _lookup_named_schema(root, ref_name)
        if (
            ref_name
            and resolved
            and (
                ref_name not in (local_defs or set())
                or ref_name in root.get("__promoted_defs", set())
            )
        ):
            return (ref_name, False)
        return _typescript_type_from_schema(root, resolved, local_defs)

    if "const" in field_schema:
        return (json.dumps(field_schema["const"]), False)

    schema_type = field_schema.get("type")
    allows_null = False
    if isinstance(schema_type, list):
        allows_null = "null" in schema_type
        non_null = [t for t in schema_type if t != "null"]
        if not non_null:
            return ("null", False)
        if len(non_null) > 1:
            variant_types: list[str] = []
            optional_by_shape = False
            for candidate in non_null:
                candidate_schema = dict(field_schema)
                candidate_schema["type"] = candidate
                inner_type, inner_optional = _typescript_type_from_schema(
                    root, candidate_schema, local_defs
                )
                optional_by_shape = optional_by_shape or inner_optional
                if inner_type not in variant_types:
                    variant_types.append(inner_type)
            return (
                nullable(" | ".join(variant_types), allows_null),
                optional_by_shape,
            )
        schema_type = non_null[0]

    match schema_type:
        case "string":
            if "enum" in field_schema and isinstance(field_schema["enum"], list):
                values = " | ".join([f'"{v}"' for v in field_schema["enum"]])
                return (nullable(values, allows_null), False)
            return (nullable("string", allows_null), False)
        case "boolean":
            return (nullable("boolean", allows_null), False)
        case "integer":
            return (nullable("number", allows_null), False)
        case "number":
            return (nullable("number", allows_null), False)
        case "array":
            item_schema = field_schema.get("items")
            item_type, _ = _typescript_type_from_schema(root, item_schema, local_defs)
            if item_type == "unknown":
                return (nullable("unknown[]", allows_null), False)
            if "|" in item_type and not item_type.strip().startswith(("(", "{")):
                item_type = f"({item_type})"
            return (nullable(f"{item_type}[]", allows_null), False)
        case "object":
            properties = field_schema.get("properties")
            additional = field_schema.get("additionalProperties", True)
            if isinstance(additional, dict) and not properties:
                value_type, _ = _typescript_type_from_schema(
                    root, additional, local_defs
                )
                return (nullable(f"Record<string, {value_type}>", allows_null), False)
            if (
                isinstance(properties, dict)
                and len(properties) == 1
                and additional is False
            ):
                ((field_name, value_schema),) = properties.items()
                value_type, _ = _typescript_type_from_schema(root, value_schema)
                return (
                    nullable(f"{{ {field_name}: {value_type} }}", allows_null),
                    False,
                )
            # R7-1 (P2): when the caller is emitting a discriminated-union
            # variant payload (`inline_objects=True`), inline the typed
            # property shape rather than widening to `Record<string, unknown>`.
            # This restores type-narrowing for `AssistantBlock::Transcript`
            # (and the other `WireAssistantBlock` variants whose `data` shape
            # is described inline in the schema). The inline emission only
            # applies to the immediate object level — nested anonymous
            # objects inside the inlined fields keep the existing widening
            # behavior.
            if inline_objects and isinstance(properties, dict) and properties:
                required_set = set(field_schema.get("required", []) or [])
                inline_parts: list[str] = []
                for inline_field, inline_schema in properties.items():
                    inline_type, inline_optional = _typescript_type_from_schema(
                        root, inline_schema, local_defs
                    )
                    suffix = (
                        ""
                        if (inline_field in required_set and not inline_optional)
                        else "?"
                    )
                    inline_parts.append(f"{inline_field}{suffix}: {inline_type}")
                return (
                    nullable(f"{{ {'; '.join(inline_parts)} }}", allows_null),
                    False,
                )
            return (nullable("Record<string, unknown>", allows_null), False)
        case _:
            return (nullable("unknown", allows_null), False)


def _schema_string_values(schema: Any) -> list[str]:
    """Collect a schema's closed string vocabulary (enum/const/union)."""
    if not isinstance(schema, dict):
        return []
    values: list[str] = []
    if isinstance(schema.get("const"), str):
        values.append(schema["const"])
    enum_values = schema.get("enum")
    if isinstance(enum_values, list):
        values.extend(value for value in enum_values if isinstance(value, str))
    for key in ("oneOf", "anyOf"):
        variants = schema.get(key)
        if isinstance(variants, list):
            for variant in variants:
                values.extend(_schema_string_values(variant))
    return list(dict.fromkeys(values))


def _schema_allows_null(schema: Any) -> bool:
    if not isinstance(schema, dict):
        return False
    schema_type = schema.get("type")
    if schema_type == "null":
        return True
    if isinstance(schema_type, list) and "null" in schema_type:
        return True
    return any(
        _schema_allows_null(variant)
        for key in ("oneOf", "anyOf")
        for variant in (schema.get(key) if isinstance(schema.get(key), list) else [])
    )


def _multi_host_error_specs(schemas: dict) -> list[dict[str, Any]]:
    """Resolve the SDK error roster from errors.json plus wire detail schemas."""
    error_schemas = schemas.get("errors", {})
    numeric_codes = error_schemas.get("JsonRpcErrorCodes")
    if not isinstance(numeric_codes, dict) or not numeric_codes:
        raise KeyError("errors.json JsonRpcErrorCodes must be a non-empty object")
    semantic_codes = set(_schema_string_values(error_schemas.get("ErrorCode", {})))
    wire_schema = schemas.get("wire-types", {})
    specs: list[dict[str, Any]] = []
    for semantic_code, rpc_code in numeric_codes.items():
        if not isinstance(semantic_code, str) or semantic_code not in semantic_codes:
            raise KeyError(
                f"JsonRpcErrorCodes contains unknown semantic code {semantic_code!r}"
            )
        if isinstance(rpc_code, bool) or not isinstance(rpc_code, int):
            raise TypeError(
                f"JsonRpcErrorCodes[{semantic_code!r}] must be an integer"
            )
        stem = _pascal_case(semantic_code)
        detail_name = f"Wire{stem}Detail"
        detail_schema = _lookup_named_schema(wire_schema, detail_name)
        if not detail_schema:
            raise KeyError(f"wire-types.json is missing {detail_name}")
        if detail_schema.get("type") != "object":
            raise TypeError(f"{detail_name} must be an object schema")
        if detail_schema.get("additionalProperties") is not False:
            raise TypeError(f"{detail_name} must reject unknown fields")
        specs.append(
            {
                "semantic_code": semantic_code,
                "rpc_code": rpc_code,
                "stem": stem,
                "class_name": f"{stem}Error",
                "detail_name": detail_name,
                "detail_schema": detail_schema,
                "schema_root": _schema_root_with_local_defs(
                    wire_schema, detail_schema
                ),
            }
        )
    return sorted(specs, key=lambda spec: abs(spec["rpc_code"]))


def _typescript_error_value_check(
    value: str,
    root: dict[str, Any],
    schema: Any,
    local_defs: set[str],
) -> str:
    if schema is True:
        return "true"
    if schema is False or not isinstance(schema, dict):
        return "false"
    variants = schema.get("anyOf") or schema.get("oneOf")
    if isinstance(variants, list) and variants:
        return (
            "("
            + " || ".join(
                _typescript_error_value_check(value, root, variant, local_defs)
                for variant in variants
            )
            + ")"
        )
    ref = schema.get("$ref")
    if isinstance(ref, str):
        resolved = _resolve_schema_ref(root, ref)
        if not resolved:
            ref_name = _resolve_schema_ref_name(ref)
            resolved = _lookup_named_schema(root, ref_name) if ref_name else {}
        return _typescript_error_value_check(value, root, resolved, local_defs)
    if "const" in schema:
        return f"{value} === {json.dumps(schema['const'])}"
    enum_values = schema.get("enum")
    if isinstance(enum_values, list):
        checks = [f"{value} === {json.dumps(item)}" for item in enum_values]
        return "(" + " || ".join(checks) + ")"
    schema_type = schema.get("type")
    if isinstance(schema_type, list):
        branches = []
        for candidate in schema_type:
            candidate_schema = dict(schema)
            candidate_schema["type"] = candidate
            branches.append(
                _typescript_error_value_check(value, root, candidate_schema, local_defs)
            )
        return "(" + " || ".join(branches) + ")"
    if schema_type == "null":
        return f"{value} === null"
    if schema_type == "string":
        return f'typeof {value} === "string"'
    if schema_type == "boolean":
        return f'typeof {value} === "boolean"'
    if schema_type in {"integer", "number"}:
        checks = [f'typeof {value} === "number"', f"Number.isFinite({value})"]
        if schema_type == "integer":
            checks.append(f"Number.isSafeInteger({value})")
        if isinstance(schema.get("minimum"), (int, float)):
            checks.append(f"{value} >= {schema['minimum']}")
        return "(" + " && ".join(checks) + ")"
    if schema_type == "array":
        item_check = _typescript_error_value_check(
            "item", root, schema.get("items", True), local_defs
        )
        return f"(Array.isArray({value}) && {value}.every((item) => {item_check}))"
    if schema_type == "object":
        return f"isErrorDetailRecord({value})"
    return "false"


def _python_error_value_check(
    value: str,
    root: dict[str, Any],
    schema: Any,
    local_defs: set[str],
) -> str:
    if schema is True:
        return "True"
    if schema is False or not isinstance(schema, dict):
        return "False"
    variants = schema.get("anyOf") or schema.get("oneOf")
    if isinstance(variants, list) and variants:
        return "(" + " or ".join(
            _python_error_value_check(value, root, variant, local_defs)
            for variant in variants
        ) + ")"
    ref = schema.get("$ref")
    if isinstance(ref, str):
        resolved = _resolve_schema_ref(root, ref)
        if not resolved:
            ref_name = _resolve_schema_ref_name(ref)
            resolved = _lookup_named_schema(root, ref_name) if ref_name else {}
        return _python_error_value_check(value, root, resolved, local_defs)
    if "const" in schema:
        return f"{value} == {schema['const']!r}"
    enum_values = schema.get("enum")
    if isinstance(enum_values, list):
        return f"{value} in {tuple(enum_values)!r}"
    schema_type = schema.get("type")
    if isinstance(schema_type, list):
        branches = []
        for candidate in schema_type:
            candidate_schema = dict(schema)
            candidate_schema["type"] = candidate
            branches.append(
                _python_error_value_check(value, root, candidate_schema, local_defs)
            )
        return "(" + " or ".join(branches) + ")"
    if schema_type == "null":
        return f"{value} is None"
    if schema_type == "string":
        return f"isinstance({value}, str)"
    if schema_type == "boolean":
        return f"isinstance({value}, bool)"
    if schema_type in {"integer", "number"}:
        number_type = "int" if schema_type == "integer" else "(int, float)"
        checks = [
            f"isinstance({value}, {number_type})",
            f"not isinstance({value}, bool)",
        ]
        if isinstance(schema.get("minimum"), (int, float)):
            checks.append(f"{value} >= {schema['minimum']}")
        return "(" + " and ".join(checks) + ")"
    if schema_type == "array":
        item_check = _python_error_value_check(
            "item", root, schema.get("items", True), local_defs
        )
        return f"(isinstance({value}, list) and all({item_check} for item in {value}))"
    if schema_type == "object":
        return f"isinstance({value}, dict)"
    return "False"


def _typescript_multi_host_error_types(schemas: dict) -> str:
    specs = _multi_host_error_specs(schemas)
    lines: list[str] = []
    for spec in specs:
        schema = spec["detail_schema"]
        root = spec["schema_root"]
        local_defs = set(schema.get("$defs", {}).keys())
        properties = schema.get("properties", {})
        required = set(schema.get("required", []))
        lines.append(f"export interface {spec['detail_name']} {{")
        for field_name, field_schema in properties.items():
            field_type, _ = _typescript_type_from_schema(root, field_schema, local_defs)
            optional = "" if field_name in required else "?"
            lines.append(f"  {field_name}{optional}: {field_type};")
        lines.extend(["}", ""])
    semantic_union = " | ".join(json.dumps(spec["semantic_code"]) for spec in specs)
    lines.extend(
        [
            f"export type MultiHostErrorCode = {semantic_union};",
            "",
            "export const MULTI_HOST_JSON_RPC_ERROR_CODES: Readonly<",
            "  Partial<Record<number, MultiHostErrorCode>>",
            "> = {",
        ]
    )
    for spec in specs:
        lines.append(f"  [{spec['rpc_code']}]: {json.dumps(spec['semantic_code'])},")
    lines.extend(
        [
            "};",
            "",
            "function isErrorDetailRecord(value: unknown): value is Record<string, unknown> {",
            '  return typeof value === "object" && value !== null && !Array.isArray(value);',
            "}",
            "",
        ]
    )
    for spec in specs:
        schema = spec["detail_schema"]
        root = spec["schema_root"]
        local_defs = set(schema.get("$defs", {}).keys())
        properties = schema.get("properties", {})
        required = set(schema.get("required", []))
        allowed = json.dumps(list(properties))
        validator_name = f"is{spec['stem']}Detail"
        lines.extend(
            [
                f"function {validator_name}(value: unknown): value is {spec['detail_name']} {{",
                "  if (!isErrorDetailRecord(value)) return false;",
                f"  const allowed = {allowed} as readonly string[];",
                "  if (!Object.keys(value).every((key) => allowed.includes(key))) return false;",
                "  return (",
            ]
        )
        checks: list[str] = []
        for field_name, field_schema in properties.items():
            value_expr = f"value.{field_name}"
            value_check = _typescript_error_value_check(
                value_expr, root, field_schema, local_defs
            )
            if field_name in required:
                checks.append(
                    f"Object.prototype.hasOwnProperty.call(value, {json.dumps(field_name)}) && {value_check}"
                )
            else:
                checks.append(
                    f"(!Object.prototype.hasOwnProperty.call(value, {json.dumps(field_name)}) || {value_check})"
                )
        if checks:
            for index, check in enumerate(checks):
                suffix = " &&" if index < len(checks) - 1 else ""
                lines.append(f"    {check}{suffix}")
        else:
            lines.append("    true")
        lines.extend(["  );", "}", ""])
    return "\n".join(lines)


def _python_multi_host_error_types(schemas: dict) -> str:
    specs = _multi_host_error_specs(schemas)
    lines: list[str] = []
    for spec in specs:
        schema = spec["detail_schema"]
        root = spec["schema_root"]
        local_defs = set(schema.get("$defs", {}).keys())
        properties = schema.get("properties", {})
        required = set(schema.get("required", []))
        lines.append(f"class {spec['detail_name']}(TypedDict, total=False):")
        for field_name, field_schema in properties.items():
            field_type, _ = _python_type_from_schema(root, field_schema, local_defs)
            wrapper = "Required" if field_name in required else "NotRequired"
            lines.append(
                f"    {_python_identifier(field_name)}: {wrapper}[{field_type}]"
            )
        if not properties:
            lines.append("    pass")
        lines.append("")
    semantic_values = ", ".join(repr(spec["semantic_code"]) for spec in specs)
    lines.extend(
        [
            f"MultiHostErrorCode = Literal[{semantic_values}]",
            "",
            "MULTI_HOST_JSON_RPC_ERROR_CODES: dict[int, MultiHostErrorCode] = {",
        ]
    )
    for spec in specs:
        lines.append(f"    {spec['rpc_code']}: {spec['semantic_code']!r},")
    lines.extend(["}", ""])
    for spec in specs:
        schema = spec["detail_schema"]
        root = spec["schema_root"]
        local_defs = set(schema.get("$defs", {}).keys())
        properties = schema.get("properties", {})
        required = set(schema.get("required", []))
        validator_name = f"_is_{spec['semantic_code'].lower()}_detail"
        lines.append(
            f"def {validator_name}(value: Any) -> TypeGuard[{spec['detail_name']}]:"
        )
        lines.append("    if not isinstance(value, dict):")
        lines.append("        return False")
        allowed_fields = tuple(properties)
        lines.append(f"    if not set(value).issubset({allowed_fields!r}):")
        lines.append("        return False")
        checks: list[str] = []
        for field_name, field_schema in properties.items():
            value_expr = f"value.get({field_name!r})"
            value_check = _python_error_value_check(
                value_expr, root, field_schema, local_defs
            )
            if field_name in required:
                checks.append(f"({field_name!r} in value and {value_check})")
            else:
                checks.append(f"({field_name!r} not in value or {value_check})")
        if checks:
            lines.append("    return (")
            for index, check in enumerate(checks):
                suffix = " and" if index < len(checks) - 1 else ""
                lines.append(f"        {check}{suffix}")
            lines.append("    )")
        else:
            lines.append("    return True")
        lines.append("")
    return "\n".join(lines)


def _typescript_multi_host_error_factories(schemas: dict) -> str:
    specs = _multi_host_error_specs(schemas)
    lines: list[str] = []
    for spec in specs:
        lines.extend(
            [
                f"export class {spec['class_name']} extends MeerkatError {{",
                f"  declare public readonly details: {spec['detail_name']};",
                "  constructor(",
                "    message: string,",
                f"    details: {spec['detail_name']},",
                "    capabilityHint?: { capability_id: string; message: string },",
                "  ) {",
                f"    super({json.dumps(spec['semantic_code'])}, message, details, capabilityHint);",
                f"    this.name = {json.dumps(spec['class_name'])};",
                "  }",
                "}",
                "",
            ]
        )
    lines.extend(
        [
            "export function meerkatErrorFromSemanticCode(",
            "  code: string,",
            "  message: string,",
            "  details?: unknown,",
            "  capabilityHint?: { capability_id: string; message: string },",
            "): MeerkatError {",
        ]
    )
    for spec in specs:
        lines.extend(
            [
                f"  if (code === {json.dumps(spec['semantic_code'])} && is{spec['stem']}Detail(details)) {{",
                f"    return new {spec['class_name']}(message, details, capabilityHint);",
                "  }",
            ]
        )
    lines.extend(
        [
            "  return new MeerkatError(code, message, details, capabilityHint);",
            "}",
            "",
            "function normalizeJsonRpcCode(code: number | string): number | undefined {",
            "  if (typeof code === \"number\") {",
            "    return Number.isInteger(code) ? code : undefined;",
            "  }",
            "  if (!/^-?\\d+$/.test(code)) return undefined;",
            "  const parsed = Number(code);",
            "  return Number.isSafeInteger(parsed) && String(parsed) === code ? parsed : undefined;",
            "}",
            "",
            "export function meerkatErrorFromJsonRpcCode(",
            "  rpcCode: number | string,",
            "  semanticCode: string | undefined,",
            "  message: string,",
            "  details?: unknown,",
            "  capabilityHint?: { capability_id: string; message: string },",
            "): MeerkatError {",
            "  const normalizedRpcCode = normalizeJsonRpcCode(rpcCode);",
            "  const mappedSemantic =",
            "    normalizedRpcCode === undefined",
            "      ? undefined",
            "      : MULTI_HOST_JSON_RPC_ERROR_CODES[normalizedRpcCode];",
            "  if (semanticCode !== undefined) {",
            "    if (mappedSemantic !== undefined && mappedSemantic !== semanticCode) {",
            "      return new MeerkatError(semanticCode, message, details, capabilityHint);",
            "    }",
            "    return meerkatErrorFromSemanticCode(",
            "      semanticCode,",
            "      message,",
            "      details,",
            "      capabilityHint,",
            "    );",
            "  }",
            "  if (mappedSemantic !== undefined) {",
            "    return meerkatErrorFromSemanticCode(",
            "      mappedSemantic,",
            "      message,",
            "      details,",
            "      capabilityHint,",
            "    );",
            "  }",
            "  return new MeerkatError(String(rpcCode), message, details, capabilityHint);",
            "}",
            "",
        ]
    )
    return "\n".join(lines)


def _python_multi_host_error_factories(schemas: dict) -> str:
    specs = _multi_host_error_specs(schemas)
    lines: list[str] = []
    for spec in specs:
        lines.extend(
            [
                f"class {spec['class_name']}(MeerkatError):",
                f"    \"\"\"Raised for {spec['semantic_code']} with validated typed details.\"\"\"",
                "",
                "    def __init__(",
                "        self,",
                "        message: str,",
                f"        details: {spec['detail_name']},",
                "        capability_hint: Any = None,",
                "    ) -> None:",
                f"        super().__init__({spec['semantic_code']!r}, message, details, capability_hint)",
                "",
                "",
            ]
        )
    lines.extend(
        [
            "def meerkat_error_from_semantic_code(",
            "    code: str,",
            "    message: str,",
            "    details: Any = None,",
            "    capability_hint: Any = None,",
            ") -> MeerkatError:",
        ]
    )
    for spec in specs:
        lines.extend(
            [
                f"    if code == {spec['semantic_code']!r} and _is_{spec['semantic_code'].lower()}_detail(details):",
                f"        return {spec['class_name']}(message, details, capability_hint)",
            ]
        )
    lines.extend(
        [
            "    return MeerkatError(code, message, details, capability_hint)",
            "",
            "",
            "def _normalize_jsonrpc_code(code: int | str) -> int | None:",
            "    if isinstance(code, bool):",
            "        return None",
            "    if isinstance(code, int):",
            "        return code",
            "    if not isinstance(code, str):",
            "        return None",
            "    try:",
            "        parsed = int(code)",
            "    except ValueError:",
            "        return None",
            "    return parsed if str(parsed) == code else None",
            "",
            "",
            "def meerkat_error_from_jsonrpc_code(",
            "    rpc_code: int | str,",
            "    semantic_code: str | None,",
            "    message: str,",
            "    details: Any = None,",
            "    capability_hint: Any = None,",
            ") -> MeerkatError:",
            "    numeric_code = _normalize_jsonrpc_code(rpc_code)",
            "    mapped_semantic = MULTI_HOST_JSON_RPC_ERROR_CODES.get(numeric_code)",
            "    if semantic_code is not None:",
            "        if mapped_semantic is not None and mapped_semantic != semantic_code:",
            "            return MeerkatError(",
            "                semantic_code, message, details, capability_hint",
            "            )",
            "        return meerkat_error_from_semantic_code(",
            "            semantic_code, message, details, capability_hint",
            "        )",
            "    if mapped_semantic is not None:",
            "        return meerkat_error_from_semantic_code(",
            "            mapped_semantic, message, details, capability_hint",
            "        )",
            "    return MeerkatError(str(rpc_code), message, details, capability_hint)",
            "",
        ]
    )
    return "\n".join(lines)


def _known_event_types(schemas: dict) -> list[str]:
    """Canonical event-type inventory from the WireEvent schema authority.

    This is the single source of truth for the fail-closed event parsers in
    every SDK: a wire frame whose ``type`` is absent from this list is a
    contract violation for a version-matched client and the parser must raise,
    not fabricate a forward-compat ``UnknownEvent``.
    """
    events_schema = schemas.get("events", {})
    wire_event = events_schema.get("WireEvent", {})
    values = wire_event.get("known_event_types", [])
    if not isinstance(values, list) or not all(isinstance(v, str) for v in values):
        raise KeyError("WireEvent.known_event_types must be a string array")
    return list(values)


def _workitem_enum(schemas: dict, field: str) -> list[str]:
    """Closed string-enum values for a ``WorkItem`` field from the schema.

    Drives the named ``WorkGraphStatus`` / ``WorkGraphPriority`` unions so SDK
    consumers stop hand-modeling them (dogma row #256).
    """
    wire_schema = schemas.get("wire-types", {})
    work_item = wire_schema.get("WorkItem", {})
    properties = work_item.get("properties", {}) if isinstance(work_item, dict) else {}
    field_schema = properties.get(field, {}) if isinstance(properties, dict) else {}
    values = field_schema.get("enum") if isinstance(field_schema, dict) else None
    if not isinstance(values, list) or not all(isinstance(v, str) for v in values):
        raise KeyError(f"WorkItem.{field} must be a closed string enum in wire-types.json")
    return list(values)


def _workgraph_event_kind_enum(schemas: dict) -> list[str]:
    """Closed string-enum values for ``WorkGraphEventKind`` from the schema.

    Drives the generated runtime event-kind inventory so SDK parsers stop
    hand-listing the closed union.
    """
    wire_schema = schemas.get("wire-types", {})
    events_response = wire_schema.get("WorkGraphEventsResponse", {})
    defs = events_response.get("$defs", {}) if isinstance(events_response, dict) else {}
    kind_schema = defs.get("WorkGraphEventKind", {}) if isinstance(defs, dict) else {}
    values = kind_schema.get("enum") if isinstance(kind_schema, dict) else None
    if not isinstance(values, list) or not all(isinstance(v, str) for v in values):
        raise KeyError(
            "WorkGraphEventKind must be a closed string enum in wire-types.json"
        )
    return list(values)


def _work_order_vocabularies(schemas: dict) -> dict[str, list[str]]:
    """The work order vocabularies the hand-written SDK readers check against.

    From the schema, so those readers list no value by hand: the order's
    states and kinds and the refusal codes (closed: a reader fails on a value
    outside the list), the ledger entry's kinds (tolerant: a reader keeps
    an entry whose kind is outside the list) and the values of `carried`
    (tolerant: a reader reads a value outside the list as `not_known`).
    """
    wire_schema = schemas.get("wire-types", {})
    read = wire_schema.get("WorkOrderRead", {})
    defs = read.get("$defs", {}) if isinstance(read, dict) else {}
    vocabularies: dict[str, list[str]] = {}
    for label, name, schema in (
        ("states", "WorkOrderState", defs.get("WorkOrderState")),
        ("kinds", "WorkOrderKind", defs.get("WorkOrderKind")),
        ("event_kinds", "WorkOrderEventKind", wire_schema.get("WorkOrderEventKind")),
        ("carried", "WorkOrderCarried", defs.get("WorkOrderCarried")),
    ):
        values = _flat_string_enum_values(schema)
        if not values:
            raise KeyError(f"{name} must be a string enum in wire-types.json")
        vocabularies[label] = values
    vocabularies["refusal_codes"] = _refusal_code_tags(wire_schema, "WireWorkOrderRefusal")
    return vocabularies


def _refusal_code_tags(wire_schema: dict, name: str) -> list[str]:
    """The `code` tags of a refusal union, in the schema's order."""
    refusal = wire_schema.get(name, {})
    variants = refusal.get("oneOf") if isinstance(refusal, dict) else None
    codes: list[str] = []
    for variant in variants if isinstance(variants, list) else []:
        properties = variant.get("properties", {}) if isinstance(variant, dict) else {}
        code = properties.get("code", {}).get("const") if isinstance(properties, dict) else None
        if not isinstance(code, str):
            raise KeyError(f"every {name} variant must carry a `code` const")
        codes.append(code)
    if not codes or len(set(codes)) != len(codes):
        raise KeyError(f"{name} must be a union tagged by distinct `code` consts")
    return codes


def _work_register_vocabularies(schemas: dict) -> dict[str, list[str]]:
    """The register vocabularies the hand-written SDK readers hold closed.

    From the schema, so those readers list no value by hand: the roles of a
    reader and of a participant, the states of a responsibility, a proposal
    and a ruling, a ruling's verdicts and the refusal codes. A reader fails
    on a value outside its list.
    """
    wire_schema = schemas.get("wire-types", {})
    readback = wire_schema.get("WorkRegisterReadback", {})
    defs = readback.get("$defs", {}) if isinstance(readback, dict) else {}
    vocabularies: dict[str, list[str]] = {}
    for label, name in (
        ("roles", "WorkRegisterRole"),
        ("participant_roles", "WorkParticipantRole"),
        ("responsibility_states", "WorkResponsibilityState"),
        ("proposal_states", "WorkProposalState"),
        ("ruling_states", "WorkRulingState"),
        ("verdicts", "WorkVerdict"),
        ("decision_strengths", "WorkDecisionStrength"),
        ("decision_certainties", "WorkDecisionCertainty"),
        ("decision_durations", "WorkDecisionDuration"),
    ):
        values = _flat_string_enum_values(defs.get(name))
        if not values:
            raise KeyError(f"{name} must be a string enum in wire-types.json")
        vocabularies[label] = values
    steps = _flat_string_enum_values(wire_schema["WorkRegisterOutcome"]["$defs"]["WorkRegisterStep"])
    if not steps:
        raise KeyError("WorkRegisterStep must be a string enum in wire-types.json")
    vocabularies["steps"] = steps
    vocabularies["refusal_codes"] = _refusal_code_tags(
        wire_schema, "WireWorkRegisterRefusal"
    )
    return vocabularies


def _contract_version_string(schemas: dict) -> str:
    version_info = schemas.get("version", {})
    return version_info.get("contract_version", "0.2.0")


def _wire_tool_result_settlement_contract(schemas: dict) -> tuple[dict, dict, list[str]] | None:
    """Read the additive result companion and its exact dependency closure."""
    wire = schemas.get("wire-types", {})
    result = _lookup_named_schema(wire, "WireToolResult")
    field = result.get("properties", {}).get("settlement_failures")
    if field is None:
        # Historical schema bundles have no companion field.
        return None
    if (
        not isinstance(field, dict)
        or field.get("type") != "array"
        or "settlement_failures" in result.get("required", [])
    ):
        raise ValueError("WireToolResult.settlement_failures must be an optional array")
    root = _schema_root_with_local_defs(wire, result)
    refs = _schema_ref_names(field)
    if not refs or any(not _lookup_named_schema(root, name) for name in refs):
        raise ValueError("WireToolResult.settlement_failures must reference a named schema")
    order = _named_schema_dependency_order(root, refs)
    return root, field, order


def generate_python_types(schemas: dict, output_dir: Path, *, has_comms: bool = True, has_skills: bool = True) -> None:
    """Generate Python type definitions from schemas."""
    output_dir.mkdir(parents=True, exist_ok=True)

    # Generate __init__.py
    init_content = '"""Generated types for Meerkat Python SDK."""\n\n'
    init_content += "from .types import *  # noqa: F401,F403\n"
    init_content += "from .errors import *  # noqa: F401,F403\n"
    init_content += (
        "from .event_inventory import (  # noqa: F401\n"
        "    KNOWN_AGENT_EVENT_TYPES,\n"
        "    is_known_agent_event_type,\n"
        ")\n"
    )
    init_content += "from .event_types import *  # noqa: F401,F403\n"
    init_content += (
        "from .version_compat import is_compatible_with  # noqa: F401\n"
    )
    _write_generated(output_dir / "__init__.py", init_content)

    # Generate types from version and wire-types schemas
    version_info = schemas.get("version", {})
    contract_version = version_info.get("contract_version", "0.2.0")

    types_content = "from __future__ import annotations\n\n"
    types_content += f'"""Generated wire types for Meerkat SDK.\n\nContract version: {contract_version}\n"""\n\n'
    types_content += "import sys\n"
    types_content += "from dataclasses import dataclass, field\n"
    types_content += "from typing import Any, Literal, Optional\n\n"
    types_content += PYTHON_TYPED_DICT_IMPORTS + "\n"
    types_content += "from .errors import MeerkatError\n\n\n"
    types_content += f'CONTRACT_VERSION = "{contract_version}"\n\n\n'
    types_content += "Value = Any\n\n\n"

    # WireUsage
    types_content += "@dataclass\nclass WireUsage:\n"
    types_content += '    """Token usage information."""\n'
    types_content += "    input_tokens: int = 0\n"
    types_content += "    output_tokens: int = 0\n"
    types_content += "    total_tokens: int = 0\n"
    types_content += "    cache_creation_tokens: Optional[int] = None\n"
    types_content += "    cache_read_tokens: Optional[int] = None\n"
    types_content += "    reasoning_tokens: Optional[int] = None\n\n\n"

    # WireTurnUsage
    types_content += "@dataclass\nclass WireTurnUsage(WireUsage):\n"
    types_content += '    """Usage of one provider request, with its accounting."""\n'
    types_content += "    accounting: Optional[dict[str, Any]] = None\n\n\n"

    # WireRunResult
    types_content += "@dataclass\nclass WireRunResult:\n"
    types_content += '    """Run result from agent execution."""\n'
    types_content += "    session_id: str = ''\n"
    types_content += "    session_ref: Optional[str] = None\n"
    types_content += "    text: str = ''\n"
    types_content += "    turns: int = 0\n"
    types_content += "    tool_calls: int = 0\n"
    types_content += "    usage: Optional[WireUsage] = None\n"
    types_content += "    run_usage: Optional[WireUsage] = None\n"
    types_content += "    request_usage: Optional[list[WireTurnUsage]] = None\n"
    types_content += "    terminal_cause_kind: Optional[str] = None\n"
    types_content += "    structured_output: Optional[Any] = None\n"
    types_content += "    extraction_error: Optional[dict[str, Any]] = None\n"
    types_content += "    schema_warnings: Optional[list[Any]] = None\n"
    types_content += "    skill_diagnostics: Optional[dict] = None\n"
    types_content += "    reasoning_effort: Optional[dict[str, Any]] = None\n\n\n"

    # WireSkillResolutionFailure
    types_content += "@dataclass\nclass WireSkillResolutionFailure:\n"
    types_content += '    """A skill a session\'s build asked for and left out."""\n'
    types_content += "    skill_key: Optional[dict[str, Any]] = None\n"
    types_content += "    reason: Optional[dict[str, Any]] = None\n\n\n"

    # WireRunAnswer
    types_content += "@dataclass\nclass WireRunAnswer(WireRunResult):\n"
    types_content += (
        '    """Run result and, beside it, the skills the session\'s build left out."""\n'
    )
    types_content += (
        "    skill_resolution_failures: Optional[list[WireSkillResolutionFailure]] = None\n\n\n"
    )

    types_content += "@dataclass\nclass WireToolResult:\n"
    types_content += '    """Tool result transcript item."""\n'
    types_content += "    tool_use_id: str = ''\n"
    types_content += "    content: Optional[WireToolResultContent] = None\n"
    types_content += "    is_error: Optional[bool] = None\n"
    result_settlement = _wire_tool_result_settlement_contract(schemas)
    if result_settlement is not None:
        root, field, _ = result_settlement
        field_type, optional_by_shape = _python_type_from_schema(root, field)
        if optional_by_shape:
            raise ValueError("WireToolResult settlement field has an unsupported Python shape")
        types_content += f"    settlement_failures: {field_type} = field(default_factory=list)\n"
    types_content += "\n\n"

    types_content += "@dataclass\nclass WireSessionHistory:\n"
    types_content += '    """Paginated transcript page."""\n'
    types_content += "    session_id: str = ''\n"
    types_content += "    session_ref: Optional[str] = None\n"
    types_content += "    message_count: int = 0\n"
    types_content += "    offset: int = 0\n"
    types_content += "    limit: Optional[int] = None\n"
    types_content += "    has_more: bool = False\n"
    types_content += "    messages: list[WireSessionMessage] = field(default_factory=list)\n\n\n"

    # WireEvent
    types_content += "@dataclass\nclass WireEvent:\n"
    types_content += '    """Event from agent execution stream."""\n'
    types_content += "    session_id: str = ''\n"
    types_content += "    sequence: int = 0\n"
    types_content += "    event: Optional[dict] = None\n"
    types_content += "    contract_version: str = ''\n\n\n"

    # CapabilitiesResponse
    types_content += "@dataclass\nclass CapabilityEntry:\n"
    types_content += '    """A single capability status."""\n'
    types_content += "    id: str = ''\n"
    types_content += "    description: str = ''\n"
    types_content += "    status: str = 'available'\n\n\n"

    types_content += "@dataclass\nclass CapabilitiesResponse:\n"
    types_content += '    """Response from capabilities/get."""\n'
    types_content += "    contract_version: str = ''\n"
    types_content += "    capabilities: list[CapabilityEntry] = field(default_factory=list)\n\n"

    # Conditional params based on available capabilities
    if has_comms:
        types_content += "\n@dataclass\nclass CommsParams:\n"
        types_content += '    """Comms parameters (available because comms capability is compiled)."""\n'
        types_content += "    keep_alive: Optional[bool] = None\n"
        types_content += "    comms_name: Optional[str] = None\n\n"
        types_content += "    peer_meta: Optional[dict[str, Any]] = None\n\n"

    if has_skills:
        types_content += "\n@dataclass\nclass SkillsParams:\n"
        types_content += '    """Skills parameters (available because skills capability is compiled)."""\n'
        types_content += "    skills_enabled: bool = False\n"
        types_content += "    skill_refs: list[dict[str, str]] = field(default_factory=list)\n\n"

    params_schema, wire_schema, params_promotion, wire_promotion = _build_contract_schema_roots(
        schemas
    )
    _log_promotion_report("params", params_promotion)
    _log_promotion_report("wire", wire_promotion)
    parser_closure = _wire_parser_closure(wire_schema, WORKGRAPH_PARSER_ROOT_TYPES)
    types_content += _PYTHON_WIRE_PARSE_PRELUDE + "\n"
    runtime_state_result_root = _runtime_state_result_root(wire_schema)
    emitted_python_dataclasses: set[str] = {"WireToolResult"}
    emitted_python_named_types: set[str] = {"WireToolResult"}
    emitted_python_alias_schemas: dict[str, str] = {}
    emitted_from_wire_parsers: set[str] = set()

    def append_python_dataclass(name: str, root_schema: dict[str, Any], default_doc: str) -> None:
        nonlocal types_content
        if name in emitted_python_dataclasses:
            return
        schema = _lookup_named_schema(root_schema, name)
        properties = schema.get("properties", {}) if isinstance(schema, dict) else {}
        required = set(schema.get("required", [])) if isinstance(schema, dict) else set()
        doc = schema.get("description", default_doc) if isinstance(schema, dict) else default_doc
        local_defs = (
            set(schema.get("$defs", {}).keys()) - emitted_python_dataclasses
            if isinstance(schema, dict)
            else set()
        )
        schema_root = dict(root_schema)
        schema_root["$defs"] = {
            **root_schema.get("$defs", {}),
            **(schema.get("$defs", {}) if isinstance(schema, dict) else {}),
        }
        # A same-named alias may have been emitted from another schema root.
        # Reuse it only when it represents this local definition's structure.
        local_defs -= {
            local_name for local_name in local_defs
            if emitted_python_alias_schemas.get(local_name)
            == _canonical_schema_key(schema_root, schema_root["$defs"][local_name])
        }
        types_content += f"\n@dataclass\nclass {name}:\n"
        types_content += f'    """{doc}"""\n'

        required_lines: list[str] = []
        optional_lines: list[str] = []
        later_fields = PYTHON_DATACLASS_LATER_FIELDS.get(name, [])
        later_lines: dict[str, str] = {}
        for field_name, field_schema in properties.items():
            python_field_name = _python_identifier(field_name)
            field_type, is_optional_type = _python_type_from_schema(
                schema_root,
                field_schema,
                local_defs,
            )
            is_required = field_name in required
            annotation = field_type
            if (
                (not is_required and not _schema_allows_null(field_schema))
                or is_optional_type
            ):
                annotation = f"Optional[{field_type}]"
            hidden = field_name in PYTHON_REPR_HIDDEN_FIELDS
            if is_required:
                if field_name in later_fields:
                    raise KeyError(
                        f"{name}.{field_name} is listed as a later field and is required"
                    )
                default = " = field(repr=False)" if hidden else ""
                required_lines.append(f"    {python_field_name}: {annotation}{default}\n")
            else:
                default = " = field(default=None, repr=False)" if hidden else " = None"
                line = f"    {python_field_name}: {annotation}{default}\n"
                if field_name in later_fields:
                    later_lines[field_name] = line
                else:
                    optional_lines.append(line)
        missing_later = [field for field in later_fields if field not in later_lines]
        if missing_later:
            raise KeyError(f"{name} lists later fields its schema does not hold: {missing_later}")
        for line in required_lines + optional_lines + [later_lines[field] for field in later_fields]:
            types_content += line
        if parser_closure.get(name) == "struct" and _lookup_named_schema(wire_schema, name) is schema:
            types_content += "\n" + _python_from_wire_method(
                name, schema_root, properties, required, local_defs, parser_closure
            )
            emitted_from_wire_parsers.add(name)
        types_content += "\n"
        emitted_python_dataclasses.add(name)
        emitted_python_named_types.add(name)

    def append_python_contract_dataclass(name: str) -> None:
        # A struct of the fail-closed parser closure is emitted from the wire
        # root, where its `from_wire` parser is defined, also when a request
        # schema carries a copy of it (`WorkOwnerKey` inside
        # `WorkOrderFilter`).
        if parser_closure.get(name) == "struct" and _lookup_named_schema(wire_schema, name):
            append_python_dataclass(name, wire_schema, f"Wire payload for {name}.")
            return
        if _lookup_named_schema(params_schema, name):
            append_python_dataclass(name, params_schema, f"Request payload for {name}.")
            return
        if _lookup_named_schema(wire_schema, name):
            append_python_dataclass(name, wire_schema, f"Wire payload for {name}.")
            return
        raise KeyError(f"schema for generated Python contract type {name} not found")

    def append_python_typed_dict(name: str, root_schema: dict[str, Any], default_doc: str) -> None:
        """Emit a closed wire struct as a named TypedDict.

        For a struct carried inside a TypedDict observation: the client
        receives it as a plain JSON object, so a dataclass would misdescribe it.
        """
        nonlocal types_content
        if name in emitted_python_named_types:
            return
        schema = _lookup_named_schema(root_schema, name)
        local_defs = set(schema.get("$defs", {}).keys())
        schema_root = _schema_root_with_local_defs(root_schema, schema)
        required = set(schema.get("required", []) or [])
        doc = schema.get("description", default_doc)
        doc_lines = str(doc).splitlines() or [""]
        doc_block = "\n".join(f"# {line}" if line else "#" for line in doc_lines)
        types_content += f"\n{doc_block}\nclass {name}(TypedDict, total=False):\n"
        properties = schema.get("properties", {})
        if not properties:
            types_content += "    pass\n"
        for field_name, field_schema in properties.items():
            field_type, _ = _python_type_from_schema(schema_root, field_schema, local_defs)
            wrapper = "Required" if field_name in required else "NotRequired"
            types_content += (
                f"    {_python_identifier(field_name)}: {wrapper}[{field_type}]\n"
            )
        types_content += "\n"
        emitted_python_named_types.add(name)

    def append_python_alias(name: str, root_schema: dict[str, Any], default_doc: str) -> None:
        nonlocal types_content
        if name in emitted_python_named_types:
            return
        schema = _lookup_named_schema(root_schema, name)
        emitted_python_alias_schemas[name] = _canonical_schema_key(
            _schema_root_with_local_defs(root_schema, schema), schema
        )
        root_ref_name = (
            _resolve_schema_ref_name(str(schema["$ref"]))
            if isinstance(schema, dict) and "$ref" in schema
            else None
        )
        if root_ref_name in emitted_python_named_types:
            doc = schema.get("description", default_doc)
            doc_lines = str(doc).splitlines() or [""]
            doc_block = "\n".join(f"# {line}" if line else "#" for line in doc_lines)
            types_content += f"\n{doc_block}\n{name} = {root_ref_name}\n"
            emitted_python_named_types.add(name)
            return
        local_defs = set(schema.get("$defs", {}).keys()) if isinstance(schema, dict) else set()
        schema_root = _schema_root_with_local_defs(root_schema, schema)
        typed_dict_variants = _one_of_typed_dict_variants(schema_root, schema)
        if typed_dict_variants is not None:
            doc = schema.get("description", default_doc)
            doc_lines = str(doc).splitlines() or [""]
            doc_block = "\n".join(f"# {line}" if line else "#" for line in doc_lines)
            types_content += f"\n{doc_block}\n"
            variant_names: list[str] = []
            discriminator, variant_entries = typed_dict_variants
            discriminator_counts: dict[str, int] = {}
            for discriminator_value, _ in variant_entries:
                discriminator_counts[discriminator_value] = (
                    discriminator_counts.get(discriminator_value, 0) + 1
                )
            for discriminator_value, variant in variant_entries:
                properties = variant.get("properties", {})
                variant_name = _typed_dict_variant_name(
                    name,
                    discriminator_value,
                    discriminator=discriminator,
                    variant=variant,
                    disambiguate=discriminator_counts[discriminator_value] > 1,
                )
                if variant_name in variant_names:
                    raise RuntimeError(
                        f"schema variants for {name} cannot be named uniquely: {variant_name}"
                    )
                variant_names.append(variant_name)
                required = set(variant.get("required", []))
                local_variant_defs = (
                    set(variant.get("$defs", {}).keys()) | local_defs
                ) - emitted_python_named_types
                # R7-1 Python lift: mirror the TS `inline_objects=True` path.
                # For each variant property whose schema is an anonymous
                # inline object (has `properties`, no `$ref`/`oneOf`/`anyOf`),
                # emit a named TypedDict for the payload BEFORE the variant
                # class and reference it from the variant. This restores the
                # TS/Python codegen symmetry that R7-1+2 (TS) opened up — every
                # inline-object variant payload now gets a typed Python shape
                # instead of widening to `dict[str, Any]`. Only the immediate
                # variant-field level is promoted; nested anonymous objects
                # inside the inlined shape still widen (matches the TS
                # `inline_objects=True`-only-at-the-immediate-level bound).
                inline_payload_blocks: list[str] = []
                inline_field_overrides: dict[str, str] = {}
                for field_name, field_schema in properties.items():
                    if not _is_inline_object_payload(field_schema):
                        continue
                    payload_name = (
                        f"{variant_name}{_pascal_case(field_name)}"
                    )
                    payload_required = set(field_schema.get("required", []) or [])
                    payload_props = field_schema.get("properties", {})
                    payload_lines = [
                        f"class {payload_name}(TypedDict, total=False):\n"
                    ]
                    for inline_field, inline_schema in payload_props.items():
                        inline_type, _ = _python_type_from_schema(
                            schema_root,
                            inline_schema,
                            local_variant_defs,
                        )
                        wrapper = (
                            "Required"
                            if inline_field in payload_required
                            else "NotRequired"
                        )
                        payload_lines.append(
                            f"    {_python_identifier(inline_field)}: "
                            f"{wrapper}[{inline_type}]\n"
                        )
                    payload_lines.append("\n")
                    inline_payload_blocks.append("".join(payload_lines))
                    inline_field_overrides[field_name] = payload_name
                for block in inline_payload_blocks:
                    types_content += block
                types_content += f"class {variant_name}(TypedDict, total=False):\n"
                for field_name, field_schema in properties.items():
                    if field_name in inline_field_overrides:
                        field_type = inline_field_overrides[field_name]
                    else:
                        field_type, _ = _python_type_from_schema(
                            schema_root,
                            field_schema,
                            local_variant_defs,
                        )
                    wrapper = "Required" if field_name in required else "NotRequired"
                    types_content += (
                        f"    {_python_identifier(field_name)}: {wrapper}[{field_type}]\n"
                    )
                types_content += "\n"
            if variant_names:
                if name in WORKGRAPH_TOLERANT_UNION_TYPES:
                    types_content += (
                        "# The variants this SDK knows. A later host may send another: its\n"
                        "# parser keeps an object whose tag it does not know as it came.\n"
                    )
                types_content += f"{name} = {' | '.join(variant_names)}\n"
                emitted_python_named_types.add(name)
                return
        external_variants = (
            _one_of_external_tagged_variants(schema)
            if name
            in {
                "MemberBuildRejection",
                "BridgeRejectionCause",
                "BridgeOutboundTaintTarget",
                "WireFlowTurnOutcome",
                "PeerDeliveryOutcome",
                "WireLiveResponseFailureStatus",
            }
            else None
        )
        if external_variants is not None:
            doc = schema.get("description", default_doc)
            doc_lines = str(doc).splitlines() or [""]
            doc_block = "\n".join(f"# {line}" if line else "#" for line in doc_lines)
            types_content += f"\n{doc_block}\n"
            union_members: list[str] = []
            for kind, tag, payload_schema in external_variants:
                if kind == "unit":
                    union_members.append(f"Literal[{tag!r}]")
                    continue
                assert isinstance(payload_schema, dict)
                variant_name = f"{name}{_pascal_case(tag)}"
                # Externally tagged tuple/newtype variants are represented as
                # a one-key object whose value is commonly a direct `$ref`
                # (for example `{ "placed": BridgeMemberIncarnation }`).
                # Preserve that exact closed shape instead of wrapping the
                # reference in an empty `*Payload` TypedDict or widening it to
                # `dict[str, T]`.
                if isinstance(payload_schema.get("$ref"), str):
                    field_type, _ = _python_type_from_schema(
                        schema_root,
                        payload_schema,
                        local_defs,
                    )
                    types_content += f"class {variant_name}(TypedDict, total=False):\n"
                    types_content += (
                        f"    {_python_identifier(tag)}: Required[{field_type}]\n\n"
                    )
                    emitted_python_named_types.add(variant_name)
                    union_members.append(variant_name)
                    continue
                payload_name = f"{variant_name}Payload"
                payload_properties = payload_schema.get("properties", {})
                payload_required = set(payload_schema.get("required", []) or [])
                types_content += f"class {payload_name}(TypedDict, total=False):\n"
                if not payload_properties:
                    types_content += "    pass\n"
                for field_name, field_schema in payload_properties.items():
                    field_type, _ = _python_type_from_schema(
                        schema_root,
                        field_schema,
                        local_defs,
                    )
                    wrapper = "Required" if field_name in payload_required else "NotRequired"
                    types_content += (
                        f"    {_python_identifier(field_name)}: {wrapper}[{field_type}]\n"
                    )
                types_content += "\n"
                types_content += f"class {variant_name}(TypedDict, total=False):\n"
                types_content += f"    {_python_identifier(tag)}: Required[{payload_name}]\n\n"
                emitted_python_named_types.update((payload_name, variant_name))
                union_members.append(variant_name)
            types_content += f"{name} = {' | '.join(union_members)}\n"
            emitted_python_named_types.add(name)
            return
        alias_type, _ = _python_type_from_schema(schema_root, schema, local_defs)
        doc = schema.get("description", default_doc) if isinstance(schema, dict) else default_doc
        # Ensure multi-line descriptions are fully commented out.
        doc_lines = str(doc).splitlines() or [""]
        doc_block = "\n".join(f"# {line}" if line else "#" for line in doc_lines)
        types_content += f"\n{doc_block}\n{name} = {alias_type}\n"
        emitted_python_named_types.add(name)

    if result_settlement is not None:
        root, _, dependencies = result_settlement
        for name in dependencies:
            if "properties" in _lookup_named_schema(root, name):
                append_python_dataclass(name, root, f"Tool result companion contract for {name}.")
            else:
                append_python_alias(name, root, f"Tool result companion contract for {name}.")

    for name in AUTH_PRINCIPAL_ALIAS_TYPES:
        append_python_alias(name, wire_schema, f"Canonical principal contract for {name}.")
    for name in AUTH_PRINCIPAL_OBJECT_TYPES:
        append_python_contract_dataclass(name)
    for name in MCP_CONFIG_HELPER_TYPES:
        append_python_contract_dataclass(name)
    types_content += "\nclass McpStdioServerConfig(TypedDict, total=False):\n"
    types_content += '    """Typed stdio variant for MCP server configuration."""\n'
    types_content += "    name: Required[str]\n"
    types_content += "    command: Required[str]\n"
    types_content += "    args: NotRequired[list[str]]\n"
    types_content += "    env: NotRequired[dict[str, str]]\n"
    types_content += "    cwd: NotRequired[str]\n"
    types_content += "    connect_timeout_secs: NotRequired[int]\n"
    types_content += "    tool_names: NotRequired[dict[str, str]]\n\n"
    types_content += "\nclass McpHttpServerConfig(TypedDict, total=False):\n"
    types_content += '    """Typed HTTP variant for MCP server configuration."""\n'
    types_content += "    name: Required[str]\n"
    types_content += "    url: Required[str]\n"
    types_content += "    headers: NotRequired[dict[str, str]]\n"
    types_content += "    transport: NotRequired[McpHttpTransport]\n"
    types_content += "    oauth_account: NotRequired[Optional[str]]\n"
    types_content += "    connect_timeout_secs: NotRequired[int]\n"
    types_content += "    tool_names: NotRequired[dict[str, str]]\n\n"
    types_content += "\nMcpServerConfig = McpStdioServerConfig | McpHttpServerConfig\n"
    for name in MCP_LIVE_CONTRACT_TYPES:
        append_python_contract_dataclass(name)
    for name in SKILL_LIST_RPC_CONTRACT_ALIAS_TYPES:
        append_python_alias(name, wire_schema, f"Wire payload for {name}.")
    for name in TOOL_IDENTITY_ALIAS_TYPES:
        append_python_alias(name, wire_schema, f"Canonical typed tool contract {name}.")
    for name in SKILL_LIST_RPC_CONTRACT_HELPER_TYPES:
        append_python_contract_dataclass(name)
    # FIX-9: emit the live-config propagation report wire mirrors **before**
    # `ConfigWriteResult` (in the K20 catalog loop) so its `live_propagation`
    # field references them as named typed shapes instead of being widened to
    # `dict[str, Any]`. The skip/refresh/close reason discriminators are
    # `oneOf` unions (aliases); the per-channel rows and the report itself are
    # objects (dataclasses). Emitted reason-first so the rows that reference
    # them resolve to named types.
    append_python_alias("WireLiveHotSwapSkipReason", wire_schema, "Wire reason a live-channel hot-swap was skipped.")
    append_python_alias("WireLiveChannelRefreshFailure", wire_schema, "Wire reason a live-channel refresh failed.")
    append_python_alias("WireLiveChannelCloseFailure", wire_schema, "Wire reason a live-channel close failed.")
    append_python_dataclass("WireLiveHotSwapSkip", wire_schema, "Wire record of a skipped live-channel hot-swap.")
    append_python_dataclass("WireLiveSwapFailure", wire_schema, "Wire record of a failed live-channel swap.")
    append_python_dataclass("WireLiveRefreshFailure", wire_schema, "Wire record of a failed live-channel refresh.")
    append_python_dataclass("WireLiveCloseFailure", wire_schema, "Wire record of a failed live-channel close.")
    append_python_dataclass(
        "WireLiveConfigPropagationReport",
        wire_schema,
        "Typed per-channel live-config propagation outcome carried by ConfigWriteResult.",
    )
    for name in K20_CATALOG_CONTRACT_TYPES:
        append_python_contract_dataclass(name)
    # `config/set` accepts a bare config object or a wrapped
    # `{config, expected_generation}` envelope (untagged union).
    append_python_alias("ConfigSetParams", wire_schema, "Request payload for config/set.")
    # Auth target unions reference the MCP and connector targets by name.
    append_python_dataclass(
        "WireMcpAuthTarget", wire_schema, "MCP server target for auth/login/* and auth/status/get."
    )
    append_python_dataclass(
        "WireMcpAuthAttempt", wire_schema, "Login attempt pending for an MCP server target."
    )
    append_python_dataclass(
        "WireConnectorSlot", wire_schema, "Connector credential slot: a realm-scoped storage address."
    )
    append_python_alias(
        "WireConnectorAccountSelection", wire_schema, "Account selection of a connector login."
    )
    append_python_dataclass(
        "WireConnectorAuthTarget", wire_schema, "Connector target for auth/login/start and complete."
    )
    append_python_dataclass(
        "WireConnectorVerifiedAccount", wire_schema, "Provider account bound to a connector slot."
    )
    append_python_alias(
        "WireScopeEvidence", wire_schema, "Owner-assigned evidence for a connector's granted scopes."
    )
    append_python_alias(
        "WireAuthErrorReason", wire_schema, "Typed reason of an auth error (RPC error.data.reason, REST reason)."
    )
    append_python_alias(
        "WireAuthErrorDetail", wire_schema, "Stable sub-kind of an auth refusal (RPC error.data.detail, REST detail)."
    )
    append_python_dataclass("WireAuthErrorData", wire_schema, "error.data of an auth RPC error.")
    append_python_dataclass("WireAuthErrorBody", wire_schema, "Body of a REST auth endpoint error.")
    for name in PUBLIC_RPC_CATALOG_ALIAS_TYPES:
        for dependency in PUBLIC_RPC_CATALOG_ALIAS_OBJECT_DEPENDENCIES.get(name, ()):
            append_python_contract_dataclass(dependency)
        alias_root = params_schema if name in PARAMS_UNION_ALIAS_TYPES else wire_schema
        append_python_alias(name, alias_root, f"Wire payload for {name}.")
    for name in PUBLIC_RPC_CATALOG_OBJECT_TYPES:
        append_python_contract_dataclass(name)
    for name in JOBS_RPC_CONTRACT_ALIAS_TYPES:
        append_python_alias(name, wire_schema, f"Durable job wire type for {name}.")
    for name in JOBS_RPC_CONTRACT_HELPER_TYPES:
        append_python_contract_dataclass(name)
    for name in JOBS_RPC_CONTRACT_TYPES:
        append_python_contract_dataclass(name)
    append_python_dataclass("MobWireParams", params_schema, "Request payload for mob/wire.")
    append_python_dataclass("MobUnwireParams", params_schema, "Request payload for mob/unwire.")
    for name in MOB_RPC_CONTRACT_TYPES:
        if name not in MOB_RPC_CONTRACT_ALIAS_TYPES:
            append_python_contract_dataclass(name)
    for name in MOB_RPC_CONTRACT_HELPER_TYPES:
        append_python_contract_dataclass(name)
    for name in WORKGRAPH_RPC_CONTRACT_TYPES:
        append_python_contract_dataclass(name)
    for name in WORKGRAPH_RPC_CONTRACT_HELPER_TYPES:
        append_python_contract_dataclass(name)
    # K21: emit the inline-object promotions as named generated types.
    for name in params_promotion["minted"]:
        append_python_dataclass(name, params_schema, f"Promoted inline object type {name}.")
    for name in wire_promotion["minted"]:
        append_python_dataclass(name, wire_schema, f"Promoted inline object type {name}.")
    for name in COMMS_SESSION_STREAM_RPC_CONTRACT_TYPES:
        append_python_contract_dataclass(name)
    for name in BRIDGE_NESTED_CONTRACT_TYPES:
        append_python_contract_dataclass(name)
    for name in BRIDGE_NESTED_ALIAS_TYPES:
        append_python_alias(name, wire_schema, f"Supervisor bridge nested type {name}.")
    for name in BRIDGE_REJECTION_NESTED_ALIAS_TYPES:
        append_python_alias(name, wire_schema, f"Supervisor bridge rejection type {name}.")
    for name in BRIDGE_REJECTION_NESTED_CONTRACT_TYPES:
        append_python_contract_dataclass(name)
    for name in SYSTEM_NOTICE_NESTED_ALIAS_TYPES:
        append_python_alias(name, wire_schema, f"System notice nested type {name}.")
    for name in SYSTEM_NOTICE_NESTED_CONTRACT_TYPES:
        append_python_contract_dataclass(name)
    append_python_dataclass("ScheduleIdParams", params_schema, "Request payload for schedule id lookups.")
    append_python_dataclass("ListSchedulesParams", params_schema, "Request payload for schedule/list.")
    append_python_dataclass("ScheduleOccurrencesParams", params_schema, "Request payload for schedule/occurrences.")
    append_python_dataclass("UpdateScheduleParams", params_schema, "Request payload for schedule/update.")
    append_python_dataclass("WireRenderMetadata", wire_schema, "Render metadata for mob member delivery.")
    append_python_alias("WireTrustedPeerIdentity", wire_schema, "Typed external peer identity.")
    append_python_dataclass("WireTrustedPeerSpec", wire_schema, "Minimal trusted peer spec for mob wiring.")
    append_python_dataclass("MobWireResult", wire_schema, "Response payload for mob/wire.")
    append_python_dataclass("MobUnwireResult", wire_schema, "Response payload for mob/unwire.")
    append_python_dataclass(
        "RuntimeStateResult",
        runtime_state_result_root,
        "Response payload for runtime-backed session status projections.",
    )
    append_python_dataclass("RealtimeAudioFormat", wire_schema, "Provider-realtime audio format descriptor.")
    append_python_dataclass("RealtimeCapabilities", wire_schema, "Provider-realtime session capability projection.")
    append_python_dataclass("RealtimeTextChunk", wire_schema, "Text chunk for provider-realtime ingress.")
    append_python_dataclass("RealtimeAudioChunk", wire_schema, "Opaque provider-realtime audio chunk.")
    append_python_dataclass("RealtimeVideoChunk", wire_schema, "Opaque provider-realtime video chunk.")
    append_python_dataclass("RealtimeImageChunk", wire_schema, "Opaque provider-realtime image chunk.")
    append_python_dataclass("LiveOpenParams", wire_schema, "Request payload for live/open.")
    # CC5/CC6: emit the typed wire mirrors **before** `LiveOpenResult` so the
    # generated dataclass references them by name (typed) rather than as
    # forward-referenced `Any` blobs.
    append_python_dataclass(
        "WireLiveChannelCapabilities",
        wire_schema,
        "Wire projection of LiveChannelCapabilities (typed-boolean matrix).",
    )
    append_python_alias(
        "WireLiveContinuityMode",
        wire_schema,
        "Wire projection of LiveContinuityMode (internally-tagged on `mode`).",
    )
    # G8 (P2): typed wire mirror for `LiveOpenResult.transport`.
    append_python_alias(
        "WireLiveTransportBootstrap",
        wire_schema,
        "Wire projection of LiveTransportBootstrap (internally-tagged on `transport`).",
    )
    append_python_alias(
        "WireLiveOpenAdvisory",
        wire_schema,
        "An advisory on a successful live/open (an open vocabulary).",
    )
    append_python_dataclass("LiveOpenResult", wire_schema, "Response payload for live/open.")
    append_python_dataclass(
        "LiveWebrtcAnswerParams",
        wire_schema,
        "Request payload for live/webrtc/answer.",
    )
    append_python_dataclass(
        "LiveWebrtcAnswerResult",
        wire_schema,
        "Response payload for live/webrtc/answer.",
    )
    append_python_dataclass("LiveChannelParams", wire_schema, "Request payload for live/{status,close,interrupt}.")
    append_python_dataclass(
        "WireLiveProviderInputLatencyReading",
        wire_schema,
        "One provider input latency reading anchored on the reflected input clock.",
    )
    append_python_dataclass(
        "WireLiveProviderInputLatency",
        wire_schema,
        "Provider input latency telemetry beside the current reflected input clock.",
    )
    append_python_dataclass("LiveStatusResult", wire_schema, "Response payload for live/status.")
    append_python_dataclass(
        "LiveAssistantOutputAvailableParams",
        wire_schema,
        "Notification payload for live/assistant_output_available.",
    )
    append_python_dataclass(
        "LiveMediaHealthRequestedParams",
        wire_schema,
        "Notification payload for live/media_health_requested.",
    )
    append_python_alias(
        "LiveAssistantPlaybackHint",
        wire_schema,
        "The playback a live/assistant_playback_hint asks the client for.",
    )
    append_python_dataclass(
        "LiveAssistantPlaybackHintParams",
        wire_schema,
        "Notification payload for live/assistant_playback_hint.",
    )
    append_python_dataclass(
        "LiveMediaHealthParams",
        wire_schema,
        "Request payload for live/media_health.",
    )
    append_python_alias(
        "LiveMediaHealthVerdict",
        wire_schema,
        "The runtime's verdict on one live/media_health report.",
    )
    append_python_dataclass(
        "LiveMediaHealthResult",
        wire_schema,
        "Response payload for live/media_health.",
    )
    append_python_dataclass("LiveSendInputParams", wire_schema, "Request payload for live/send_input.")
    append_python_dataclass(
        "LiveSendInputErrorData",
        wire_schema,
        "Typed JSON-RPC error data for scoped live/send_input rejections.",
    )
    append_python_dataclass("LiveTruncateParams", wire_schema, "Request payload for live/truncate.")
    append_python_dataclass(
        "LivePlaybackCompleteParams",
        wire_schema,
        "Request payload for live/playback_complete.",
    )
    # G9 (P2): typed wire mirror for `LiveCommitInputParams.response_modality`,
    # then the params dataclass that references it.
    append_python_alias(
        "WireLiveResponseModality",
        wire_schema,
        "Wire projection of LiveResponseModality (internally-tagged on `modality`).",
    )
    append_python_dataclass(
        "LiveCommitInputParams",
        wire_schema,
        "Request payload for live/commit_input with optional response_modality override.",
    )
    # R4-5 (P3): typed wire mirror for `live/refresh`.
    # `LiveRefreshStatus` is a tagged union (today: only `queued`; the enum is
    # `non_exhaustive` so future variants land here without breaking the wire);
    # `LiveRefreshResult` carries the typed `status` discriminator.
    append_python_alias(
        "LiveRefreshStatus",
        wire_schema,
        "Wire projection of LiveRefreshStatus (internally-tagged on `status`; today: only `queued`).",
    )
    append_python_dataclass(
        "LiveRefreshResult",
        wire_schema,
        "Response payload for live/refresh: typed `status` discriminator.",
    )
    append_python_alias(
        "LiveCloseStatus",
        wire_schema,
        "Wire projection of LiveCloseStatus (today: only `closed`).",
    )
    append_python_dataclass(
        "LiveCloseResult",
        wire_schema,
        "Response payload for live/close: typed `status` discriminator.",
    )
    # #234: typed live-command results (send_input/commit_input/interrupt/truncate).
    # Each is a dataclass carrying the typed `status` discriminator; emit the
    # status alias first so the result's `status` field references the named union.
    append_python_alias(
        "LiveSendInputStatus",
        wire_schema,
        "Wire projection of LiveSendInputStatus (today: only `sent`).",
    )
    append_python_dataclass(
        "LiveSendInputResult",
        wire_schema,
        "Response payload for live/send_input: typed `status` discriminator.",
    )
    append_python_alias(
        "LiveCommitInputStatus",
        wire_schema,
        "Wire projection of LiveCommitInputStatus (today: only `committed`).",
    )
    append_python_dataclass(
        "LiveCommitInputResult",
        wire_schema,
        "Response payload for live/commit_input: typed `status` discriminator.",
    )
    append_python_alias(
        "LiveInterruptStatus",
        wire_schema,
        "Wire projection of LiveInterruptStatus (today: only `interrupted`).",
    )
    append_python_dataclass(
        "LiveInterruptResult",
        wire_schema,
        "Response payload for live/interrupt: typed `status` discriminator.",
    )
    append_python_alias(
        "LiveTruncateStatus",
        wire_schema,
        "Wire projection of LiveTruncateStatus (today: only `truncated`).",
    )
    append_python_dataclass(
        "LiveTruncateResult",
        wire_schema,
        "Response payload for live/truncate: typed `status` discriminator.",
    )
    append_python_alias(
        "LivePlaybackCompleteStatus",
        wire_schema,
        "Wire projection of LivePlaybackCompleteStatus (today: only `completed`).",
    )
    append_python_dataclass(
        "LivePlaybackCompleteResult",
        wire_schema,
        "Response payload for live/playback_complete: typed `status` discriminator.",
    )
    # FIX-SDK-OBS: typed wire mirrors for adapter observations and their
    # tagged-payload helpers. Aliases (not dataclasses) because each is a
    # discriminated union (internally tagged on `observation` / `status` /
    # `code` / `kind`). `RealtimeTranscriptEvent` is referenced by the
    # `realtime_transcript` variant payload; emit it explicitly so the
    # generated reference resolves.
    append_python_alias(
        "RealtimeTranscriptEvent",
        wire_schema,
        "Provider-realtime transcript event (tagged on `type`).",
    )
    append_python_alias(
        "RealtimeTranscriptRole",
        wire_schema,
        "Provider-neutral role for a realtime transcript item.",
    )
    append_python_alias(
        "WireLiveDegradationReason",
        wire_schema,
        "Wire projection of LiveDegradationReason (tagged on `kind`).",
    )
    append_python_alias(
        "WireLiveCloseReason",
        wire_schema,
        "Typed cause of a runtime-initiated live channel close.",
    )
    append_python_alias(
        "WireLiveAdapterStatus",
        wire_schema,
        "Wire projection of LiveAdapterStatus (tagged on `status`).",
    )
    # R7-2 (P2): typed wire mirror for `WireLiveAdapterErrorCode::ConfigRejected.reason`.
    # Emit the named alias before `WireLiveAdapterErrorCode` so the generated
    # `config_rejected` variant references the typed discriminated union by name.
    append_python_alias(
        "WireLiveConfigRejectionReason",
        wire_schema,
        "Wire projection of LiveConfigRejectionReason (tagged on `kind`).",
    )
    append_python_alias(
        "WireLiveAdapterErrorCode",
        wire_schema,
        "Wire projection of LiveAdapterErrorCode (tagged on `code`).",
    )
    # #1883: typed `turn_failed.failure`, emitted before
    # `WireLiveAdapterObservation` so its variant references them by name.
    append_python_alias(
        "WireLiveResponseFailureStatus",
        wire_schema,
        "How a live response ended without completing.",
    )
    append_python_typed_dict(
        "WireLiveResponseFailure",
        wire_schema,
        "How a live response ended without completing; route on `status`.",
    )
    append_python_alias(
        "WireLiveAdapterObservation",
        wire_schema,
        "Wire projection of LiveAdapterObservation (tagged on `observation`).",
    )
    append_python_dataclass(
        "RuntimeAcceptResult",
        wire_schema,
        "Response payload for runtime-backed input submission.",
    )
    append_python_dataclass("WireInputStateHistoryEntry", wire_schema, "Input transition history entry.")
    append_python_dataclass("WireInputState", wire_schema, "Runtime input state snapshot.")
    append_python_dataclass("ScheduleListResult", wire_schema, "Response payload for schedule/list.")
    append_python_dataclass("ScheduleOccurrencesResult", wire_schema, "Response payload for schedule/occurrences.")
    append_python_dataclass(
        "WireResolvedModelCapabilities",
        schemas.get("models", {}),
        "Stable resolved capability projection.",
    )
    append_python_dataclass("WireSessionInfo", wire_schema, "Detailed session metadata payload.")
    append_python_dataclass("WireSessionSummary", wire_schema, "Session summary payload returned by session/list.")
    # ContractVersion is schema-local on models/runtime-host contracts and is
    # promoted into the shared wire lookup root above. Emitting it from the
    # raw models artifact misses that nested definition and silently produces
    # an empty class, even though RuntimeHostCapabilities references the
    # three-field version triple.
    append_python_dataclass("ContractVersion", wire_schema, "Semantic contract version triple.")
    append_python_dataclass("CatalogModelEntry", schemas.get("models", {}), "Catalog model entry.")
    append_python_dataclass("ProviderCatalog", schemas.get("models", {}), "Provider grouping in the model catalog.")
    append_python_dataclass("ModelsCatalogResponse", schemas.get("models", {}), "Response payload for models/catalog.")
    append_python_dataclass("WireModelProfile", schemas.get("models", {}), "Wire-level model capability profile.")
    append_python_dataclass("WireAssistantImageRef", wire_schema, "Generated assistant image reference.")
    append_python_dataclass("WireGenerateImageRequest", wire_schema, "Canonical generate_image request payload.")
    append_python_dataclass("WireGenerateImageExecutionPlan", wire_schema, "Provider-owned image generation execution plan.")
    append_python_dataclass("WireImageGenerationToolResult", wire_schema, "Canonical generate_image tool result payload.")

    # Phase 4c — auth-binding wire types.
    append_python_dataclass("WireAuthBindingRef", wire_schema, "Session-facing reference to a binding inside a realm.")
    append_python_dataclass("WireBackendProfile", wire_schema, "Backend profile projected for the wire.")
    append_python_dataclass("WireAuthProfile", wire_schema, "Auth profile projected for the wire (secret material not included).")
    append_python_dataclass("WireProviderBinding", wire_schema, "Provider binding: backend+auth pair plus policy.")
    append_python_dataclass("WireRealmConnectionSet", wire_schema, "Full realm connection set (backends, auth profiles, bindings).")
    append_python_dataclass("WireBindingIdentity", wire_schema, "Binding identity returned by auth response envelopes.")
    append_python_dataclass("WireAuthProfileCreated", wire_schema, "Response payload for auth/profile/create.")
    append_python_dataclass("WireAuthProfileDetail", wire_schema, "Response payload for auth/profile/get.")
    append_python_dataclass("WireAuthProfileCleared", wire_schema, "Response payload for auth/profile/delete and auth/logout.")
    append_python_dataclass("WireMcpAuthTarget", wire_schema, "MCP server target for auth/login/* and auth/status/get.")
    append_python_dataclass("WireMcpAuthStatus", wire_schema, "Authorization status of an MCP server target.")
    append_python_alias("WireLoginStart", wire_schema, "Response payload for auth/login/start.")
    append_python_alias("WireLoginReady", wire_schema, "Ready response payload for auth login completion.")
    append_python_dataclass("WireDeviceStart", wire_schema, "Response payload for auth/login/device_start.")
    append_python_dataclass("WireRealmSummary", wire_schema, "Realm summary returned by realm/list.")
    append_python_dataclass("WireRealmList", wire_schema, "Response payload for realm/list.")
    append_python_dataclass("WireAuthProfilesList", wire_schema, "Response payload for auth/profile/list.")
    append_python_dataclass("WireAuthStatus", wire_schema, "Auth profile health snapshot.")
    append_python_dataclass("WireAuthStatusDetail", wire_schema, "Binding-scoped auth profile health snapshot.")
    append_python_alias("WireAuthError", wire_schema, "Auth error (tagged variant).")

    # Keep aliases after the dataclasses they reference. Unlike annotations, alias
    # assignments are evaluated eagerly at import time.
    append_python_alias("WireContentBlock", wire_schema, "Wire-safe content block.")
    append_python_alias("WireContentInput", wire_schema, "Wire-safe content input.")
    for name in MOB_RPC_CONTRACT_ALIAS_TYPES:
        append_python_alias(name, wire_schema, f"Mob RPC helper wire type for {name}.")

    def append_python_tolerant_status_word(name: str) -> None:
        """A status word whose vocabulary may grow: the known words beside
        any other string (see WORKGRAPH_TOLERANT_STATUS_WORD_TYPES)."""
        nonlocal types_content
        if name in emitted_python_named_types:
            return
        schema = _lookup_named_schema(wire_schema, name)
        values = _flat_string_enum_values(schema)
        if values is None:
            raise KeyError(f"{name} is no flat string vocabulary: it cannot be a tolerant status word")
        emitted_python_alias_schemas[name] = _canonical_schema_key(
            _schema_root_with_local_defs(wire_schema, schema), schema
        )
        doc = schema.get("description", f"WorkGraph RPC helper wire type for {name}.")
        doc_lines = str(doc).splitlines() or [""]
        doc_block = "\n".join(f"# {line}" if line else "#" for line in doc_lines)
        known = ", ".join(repr(v) for v in values)
        types_content += (
            f"\n{doc_block}\n"
            "# A status word: the values listed are the ones this version knows, and a\n"
            "# reader keeps any other word as it is.\n"
            f"{name} = Literal[{known}] | str\n"
        )
        emitted_python_named_types.add(name)

    for name in WORKGRAPH_RPC_CONTRACT_ALIAS_TYPES:
        if name in WORKGRAPH_TOLERANT_STATUS_WORD_TYPES:
            append_python_tolerant_status_word(name)
            continue
        # An alias only a request carries lives in the params root.
        alias_root = (
            wire_schema if _lookup_named_schema(wire_schema, name) else params_schema
        )
        append_python_alias(name, alias_root, f"WorkGraph RPC helper wire type for {name}.")
    # Row #256: emit the WorkGraph status/priority closed unions as named
    # generated Literal aliases derived from the WorkItem schema's closed enums.
    work_status = ", ".join(json.dumps(v) for v in _workitem_enum(schemas, "status"))
    work_priority = ", ".join(json.dumps(v) for v in _workitem_enum(schemas, "priority"))
    types_content += f"\nWorkGraphStatus = Literal[{work_status}]\n"
    types_content += f"\nWorkGraphPriority = Literal[{work_priority}]\n"
    # Work orders: the refusal codes as a named Literal alias, derived from
    # the `code` tags of the refusal union, for the closed check of the
    # hand-written reader (`meerkat/work_orders.py`).
    work_order_refusal_codes = ", ".join(
        json.dumps(v) for v in _work_order_vocabularies(schemas)["refusal_codes"]
    )
    types_content += f"\nWorkOrderRefusalCode = Literal[{work_order_refusal_codes}]\n"
    # The responsibility register: its refusal codes, likewise, for the
    # closed check of `meerkat/work_register.py`.
    work_register_refusal_codes = ", ".join(
        json.dumps(v) for v in _work_register_vocabularies(schemas)["refusal_codes"]
    )
    types_content += (
        f"\nWorkRegisterRefusalCode = Literal[{work_register_refusal_codes}]\n"
    )
    append_python_alias("McpLiveOperation", wire_schema, "Shared operation kind for live MCP operations.")
    append_python_alias("McpLiveOpStatus", wire_schema, "Shared status for live MCP operations.")
    for name in MCP_CONFIG_ALIAS_TYPES:
        root_schema = params_schema if _lookup_named_schema(params_schema, name) else wire_schema
        append_python_alias(name, root_schema, f"MCP config alias {name}.")
    append_python_alias("MobPeerTarget", wire_schema, "Target for a mob wire/unwire call.")
    append_python_alias("WireHandlingMode", wire_schema, "Public handling mode for mob member delivery.")
    append_python_alias("WireRenderClass", wire_schema, "Public render class contract for mob member delivery.")
    append_python_alias("WireRenderSalience", wire_schema, "Public render salience contract for mob member delivery.")
    append_python_alias("WireRuntimeState", wire_schema, "Public runtime state projection used by RPC surfaces.")
    append_python_alias("RealtimeTurningMode", wire_schema, "Provider-realtime turning mode.")
    append_python_alias("RealtimeInputKind", wire_schema, "Provider-realtime input kind.")
    append_python_alias("RealtimeOutputKind", wire_schema, "Provider-realtime output kind.")
    append_python_alias("RealtimeInputChunk", wire_schema, "Provider-realtime input chunk union.")
    append_python_alias("LiveInputChunkWire", wire_schema, "Live RPC input chunk union (audio | text).")
    append_python_alias(
        "RuntimeAcceptOutcomeType",
        wire_schema,
        "Discriminator for runtime-backed input submission responses.",
    )
    append_python_alias("WireInputLifecycleState", wire_schema, "Public input lifecycle state projection used by RPC surfaces.")
    append_python_alias("WireStopReason", wire_schema, "Canonical stop reason for transcript messages.")
    append_python_alias("WireToolResultContent", wire_schema, "Wire-safe tool result content.")
    # R8 (P2): emit `WireProvider` string-enum alias so
    # `ChannelIdentitySwap.from_provider`/`to_provider` are typed.
    append_python_alias(
        "WireProvider",
        wire_schema,
        "Wire-safe projection of Provider with correct serde renames.",
    )
    # R7-1 (P2): emit `WireTranscriptSource` alias before `WireAssistantBlock`
    # so the generated `Transcript` variant's inline `data.source` field
    # references the typed `kind`-tagged union by name.
    append_python_alias(
        "WireProviderMeta",
        wire_schema,
        "Provider continuity metadata for transcript blocks.",
    )
    append_python_alias(
        "WireTranscriptSource",
        wire_schema,
        "Wire projection of TranscriptSource (tagged on `kind`).",
    )
    append_python_alias("WireAssistantBlock", wire_schema, "Block assistant transcript item.")
    # Emit every named schema reachable from the public transcript-edit roots.
    # The dependency list is derived from the schema artifact, not maintained
    # beside it, so adding a new typed transcript arm cannot silently widen the
    # generated SDK field back to `dict[str, Any]`.
    for name in _named_schema_dependency_order(
        params_schema,
        SESSION_TRANSCRIPT_SCHEMA_ROOTS,
    ):
        schema = _lookup_named_schema(params_schema, name)
        if _is_plain_object_schema(schema):
            append_python_dataclass(
                name,
                params_schema,
                f"Fork transcript replacement helper type for {name}.",
            )
        else:
            append_python_alias(
                name,
                params_schema,
                f"Fork transcript replacement helper type for {name}.",
            )
    append_python_alias("WireImageOperationPhase", wire_schema, "Machine-owned image operation phase.")
    append_python_alias("WireModelTier", schemas.get("models", {}), "Wire-level model recommendation tier.")
    append_python_alias(
        "CommsCommandRequest",
        wire_schema,
        "Typed comms/send command (serde-tagged on `kind`).",
    )
    for name in COMMS_SESSION_STREAM_RPC_CONTRACT_ALIAS_TYPES:
        # Only a top-level params owner outranks the standalone wire schema.
        # `_lookup_named_schema` also sees schema-local `$defs`; selecting one
        # of those flattened copies can erase its own referenced definitions
        # (BridgeCommand.objective_id was the first concrete regression).
        root_schema = params_schema if isinstance(params_schema.get(name), dict) else wire_schema
        append_python_alias(name, root_schema, f"Comms/session-stream RPC contract for {name}.")
    wire_session_message_schema = _lookup_named_schema(
        wire_schema, "WireSessionMessage"
    )
    wire_session_message_root = _schema_root_with_local_defs(
        wire_schema, wire_session_message_schema
    )
    system_notice_root = dict(wire_session_message_root)
    system_notice_schema = dict(
        _lookup_named_schema(wire_session_message_root, "SystemNoticeBlock")
    )
    system_notice_schema["$defs"] = wire_session_message_schema.get("$defs", {})
    system_notice_root["SystemNoticeBlock"] = system_notice_schema
    append_python_alias(
        "SystemNoticeBlock",
        system_notice_root,
        "Typed runtime-authored system-notice transcript block.",
    )
    # `WireSessionMessage::BlockAssistant.realtime_origin` references the
    # auto-promoted `Realtime*` def by name; emit it and the named defs it
    # references so every reference resolves.
    append_python_alias("SessionId", wire_session_message_root, "Session identifier.")
    append_python_alias("LiveChannelId", wire_session_message_root, "Live channel identifier.")
    append_python_dataclass(
        "LiveContextObservationId",
        wire_session_message_root,
        "Opaque live context-observation provenance identifier.",
    )
    append_python_dataclass(
        "RealtimeMessageOrigin",
        wire_session_message_root,
        "Realtime provenance of a transcript row the realtime materializer committed.",
    )
    append_python_alias(
        "WireSessionMessage",
        wire_schema,
        "Canonical role-discriminated transcript message.",
    )
    append_python_alias(
        "WireHistoryRow",
        wire_schema,
        "Exact canonical transcript row used by member history.",
    )
    # K21: module-level fail-closed parsers for the workgraph union/enum
    # aliases (struct types carry `from_wire` classmethods inline).
    types_content += "\n\n" + _python_alias_parsers(wire_schema, parser_closure)
    missing_struct_parsers = sorted(
        name
        for name, kind in parser_closure.items()
        if kind == "struct" and name not in emitted_from_wire_parsers
    )
    if missing_struct_parsers:
        raise RuntimeError(
            "workgraph parser closure includes struct types emitted without a "
            f"`from_wire` parser: {missing_struct_parsers}"
        )
    not_generated = sorted(set(PYTHON_DATACLASS_LATER_FIELDS) - emitted_python_dataclasses)
    if not_generated:
        raise KeyError(
            f"PYTHON_DATACLASS_LATER_FIELDS names no generated dataclass: {not_generated}"
        )
    _write_generated(output_dir / "types.py", types_content)

    # Generate error types
    errors_content = '"""Generated error types for Meerkat SDK."""\n\n'
    errors_content += "from __future__ import annotations\n\n"
    errors_content += "import sys\n"
    errors_content += "from typing import Any, Literal, Optional, TypeGuard\n\n"
    errors_content += PYTHON_TYPED_DICT_IMPORTS + "\n\n"
    errors_content += _python_multi_host_error_types(schemas) + "\n\n"
    errors_content += "class MeerkatError(Exception):\n"
    errors_content += '    """Base error for Meerkat SDK."""\n\n'
    errors_content += "    def __init__(self, code: str, message: str, details=None, capability_hint=None):\n"
    errors_content += "        super().__init__(message)\n"
    errors_content += "        self.code = code\n"
    errors_content += "        self.message = message\n"
    errors_content += "        self.details = details\n"
    errors_content += "        self.capability_hint = capability_hint\n\n\n"

    errors_content += "class CapabilityUnavailableError(MeerkatError):\n"
    errors_content += '    """Raised when a capability is not available."""\n'
    errors_content += "    pass\n\n\n"

    errors_content += "class SessionNotFoundError(MeerkatError):\n"
    errors_content += '    """Raised when a session is not found."""\n'
    errors_content += "    pass\n\n\n"

    errors_content += "class SkillNotFoundError(MeerkatError):\n"
    errors_content += '    """Raised when a skill reference cannot be resolved."""\n'
    errors_content += "    pass\n\n\n"

    errors_content += _python_multi_host_error_factories(schemas)

    _write_generated(output_dir / "errors.py", errors_content)


def generate_typescript_types(schemas: dict, output_dir: Path, *, has_comms: bool = True, has_skills: bool = True) -> None:
    """Generate TypeScript type definitions from schemas."""
    output_dir.mkdir(parents=True, exist_ok=True)

    version_info = schemas.get("version", {})
    contract_version = version_info.get("contract_version", "0.2.0")

    # Generate types
    types_content = f"// Generated wire types for Meerkat SDK\n// Contract version: {contract_version}\n\n"
    types_content += 'import { MeerkatError } from "./errors.js";\n\n'
    types_content += f'export const CONTRACT_VERSION = "{contract_version}";\n\n'
    types_content += "export type Value = unknown;\n\n"
    types_content += _TYPESCRIPT_WIRE_PARSE_PRELUDE + "\n"

    types_content += "export interface WireUsage {\n"
    types_content += "  input_tokens: number;\n"
    types_content += "  output_tokens: number;\n"
    types_content += "  total_tokens: number;\n"
    types_content += "  cache_creation_tokens?: number;\n"
    types_content += "  cache_read_tokens?: number;\n"
    types_content += "  reasoning_tokens?: number;\n"
    types_content += "}\n\n"

    types_content += "export interface WireTurnUsage extends WireUsage {\n"
    types_content += "  accounting: {\n"
    types_content += "    provider: string;\n"
    types_content += "    model: string;\n"
    types_content += "    presented_tokens: number;\n"
    types_content += "    convention: string;\n"
    types_content += "    aggregation: string;\n"
    types_content += "  };\n"
    types_content += "}\n\n"

    types_content += "export interface WireRunResult {\n"
    types_content += "  session_id: string;\n"
    types_content += "  session_ref?: string;\n"
    types_content += "  text: string;\n"
    types_content += "  turns: number;\n"
    types_content += "  tool_calls: number;\n"
    types_content += "  usage: WireUsage;\n"
    types_content += "  run_usage?: WireUsage;\n"
    types_content += "  request_usage?: WireTurnUsage[];\n"
    types_content += "  terminal_cause_kind?: string;\n"
    types_content += "  structured_output?: unknown;\n"
    types_content += "  extraction_error?: { last_output: string; attempts: number; reason: string };\n"
    types_content += "  schema_warnings?: Array<{ provider: string; path: string; message: string }>;\n"
    types_content += (
        "  reasoning_effort?: { requested: string; sent: Array<{ level: string; provider: string; "
        "model: string; route: { backend: string; api: string }; fields: string[]; facts: string; "
        "decided_by: string; requests: number }> };\n"
    )
    types_content += "}\n\n"

    types_content += "export interface WireSkillResolutionFailure {\n"
    types_content += "  skill_key?: SkillKey;\n"
    types_content += "  reason: { reason_type: string } & Record<string, unknown>;\n"
    types_content += "}\n\n"

    types_content += "export interface WireRunAnswer extends WireRunResult {\n"
    types_content += "  skill_resolution_failures?: WireSkillResolutionFailure[];\n"
    types_content += "}\n\n"

    types_content += "export interface WireToolResult {\n"
    types_content += "  tool_use_id: string;\n"
    types_content += "  content: WireToolResultContent;\n"
    types_content += "  is_error?: boolean;\n"
    result_settlement = _wire_tool_result_settlement_contract(schemas)
    if result_settlement is not None:
        root, field, _ = result_settlement
        field_type, optional_by_shape = _typescript_type_from_schema(root, field)
        if optional_by_shape:
            raise ValueError("WireToolResult settlement field has an unsupported TypeScript shape")
        types_content += f"  settlement_failures?: {field_type};\n"
    types_content += "}\n\n"

    types_content += "export interface WireSessionHistory {\n"
    types_content += "  session_id: string;\n"
    types_content += "  session_ref?: string;\n"
    types_content += "  message_count: number;\n"
    types_content += "  offset: number;\n"
    types_content += "  limit?: number;\n"
    types_content += "  has_more: boolean;\n"
    types_content += "  messages: WireSessionMessage[];\n"
    types_content += "}\n\n"

    types_content += "export interface WireEvent {\n"
    types_content += "  session_id: string;\n"
    types_content += "  sequence: number;\n"
    types_content += "  event: Record<string, unknown>;\n"
    types_content += "  contract_version: string;\n"
    types_content += "}\n\n"

    types_content += "export interface CapabilityEntry {\n"
    types_content += "  id: string;\n"
    types_content += "  description: string;\n"
    types_content += "  status: string;\n"
    types_content += "}\n\n"

    types_content += "export interface CapabilitiesResponse {\n"
    types_content += "  contract_version: string;\n"
    types_content += "  capabilities: CapabilityEntry[];\n"
    types_content += "}\n"

    # Conditional params based on available capabilities
    if has_comms:
        types_content += "\nexport interface CommsParams {\n"
        types_content += "  keep_alive?: boolean | null;\n"
        types_content += "  comms_name?: string;\n"
        types_content += "  peer_meta?: Record<string, unknown>;\n"
        types_content += "}\n"

    if has_skills:
        types_content += "\nexport interface SkillsParams {\n"
        types_content += "  skills_enabled: boolean;\n"
        types_content += "  skill_refs: Array<{ source_uuid: string; skill_name: string }>;\n"
        types_content += "}\n"

    params_schema, wire_schema, params_promotion, wire_promotion = _build_contract_schema_roots(
        schemas
    )
    parser_closure = _wire_parser_closure(wire_schema, WORKGRAPH_PARSER_ROOT_TYPES)
    runtime_state_result_root = _runtime_state_result_root(wire_schema)
    emitted_typescript_interfaces: set[str] = {"WireToolResult"}
    emitted_typescript_named_types: set[str] = {"WireToolResult"}
    emitted_typescript_alias_schemas: dict[str, str] = {}

    def append_typescript_interface(name: str, root_schema: dict[str, Any]) -> None:
        nonlocal types_content
        if name in emitted_typescript_interfaces:
            return
        schema = _lookup_named_schema(root_schema, name)
        properties = schema.get("properties", {}) if isinstance(schema, dict) else {}
        required = set(schema.get("required", [])) if isinstance(schema, dict) else set()
        local_defs = (
            set(schema.get("$defs", {}).keys()) - emitted_typescript_interfaces
            if isinstance(schema, dict)
            else set()
        )
        schema_root = dict(root_schema)
        schema_root["$defs"] = {
            **root_schema.get("$defs", {}),
            **(schema.get("$defs", {}) if isinstance(schema, dict) else {}),
        }
        # Preserve aliases only across structurally matching schema roots,
        # as in the Python emitter above.
        local_defs -= {
            local_name for local_name in local_defs
            if emitted_typescript_alias_schemas.get(local_name)
            == _canonical_schema_key(schema_root, schema_root["$defs"][local_name])
        }
        types_content += f"\nexport interface {name} {{\n"
        for field_name, field_schema in properties.items():
            field_type, optional_by_type = _typescript_type_from_schema(
                schema_root,
                field_schema,
                local_defs,
            )
            optional = "?" if (field_name not in required or optional_by_type) else ""
            types_content += f"  {field_name}{optional}: {field_type};\n"
        types_content += "}\n"
        emitted_typescript_interfaces.add(name)
        emitted_typescript_named_types.add(name)

    def append_typescript_contract_interface(name: str) -> None:
        if _lookup_named_schema(params_schema, name):
            append_typescript_interface(name, params_schema)
            return
        if _lookup_named_schema(wire_schema, name):
            append_typescript_interface(name, wire_schema)
            return
        raise KeyError(f"schema for generated TypeScript contract type {name} not found")

    def append_typescript_alias(name: str, root_schema: dict[str, Any]) -> None:
        nonlocal types_content
        if name in emitted_typescript_named_types:
            return
        schema = _lookup_named_schema(root_schema, name)
        emitted_typescript_alias_schemas[name] = _canonical_schema_key(
            _schema_root_with_local_defs(root_schema, schema), schema
        )
        root_ref_name = (
            _resolve_schema_ref_name(str(schema["$ref"]))
            if isinstance(schema, dict) and "$ref" in schema
            else None
        )
        if root_ref_name in emitted_typescript_named_types:
            types_content += f"\nexport type {name} = {root_ref_name};\n"
            emitted_typescript_named_types.add(name)
            return
        local_defs = set(schema.get("$defs", {}).keys()) if isinstance(schema, dict) else set()
        schema_root = _schema_root_with_local_defs(root_schema, schema)
        typed_dict_variants = _one_of_typed_dict_variants(schema_root, schema)
        if typed_dict_variants is not None:
            variant_names: list[str] = []
            discriminator, variant_entries = typed_dict_variants
            discriminator_counts: dict[str, int] = {}
            for discriminator_value, _ in variant_entries:
                discriminator_counts[discriminator_value] = (
                    discriminator_counts.get(discriminator_value, 0) + 1
                )
            for discriminator_value, variant in variant_entries:
                properties = variant.get("properties", {})
                variant_name = _typed_dict_variant_name(
                    name,
                    discriminator_value,
                    discriminator=discriminator,
                    variant=variant,
                    disambiguate=discriminator_counts[discriminator_value] > 1,
                )
                if variant_name in variant_names:
                    raise RuntimeError(
                        f"schema variants for {name} cannot be named uniquely: {variant_name}"
                    )
                variant_names.append(variant_name)
                required = set(variant.get("required", []))
                local_variant_defs = (
                    set(variant.get("$defs", {}).keys()) | local_defs
                ) - emitted_typescript_named_types
                types_content += f"\nexport interface {variant_name} {{\n"
                for field_name, field_schema in properties.items():
                    # R7-1 (P2): inline anonymous-object payload schemas so
                    # discriminated-union variant data shapes (e.g.
                    # `WireAssistantBlock::Transcript`'s `data: { text,
                    # source, meta }`) emit a typed structural shape rather
                    # than `Record<string, unknown>`. Only the immediate
                    # variant-field level is inlined; nested anonymous
                    # objects inside the inlined shape still widen.
                    field_type, _ = _typescript_type_from_schema(
                        schema_root,
                        field_schema,
                        local_variant_defs,
                        inline_objects=True,
                    )
                    optional = "" if field_name in required else "?"
                    types_content += f"  {field_name}{optional}: {field_type};\n"
                types_content += "}\n"
            if variant_names:
                if name in WORKGRAPH_TOLERANT_UNION_TYPES:
                    types_content += (
                        "\n/** The variants this SDK knows. A later host may send another: its"
                        " parser keeps an object whose tag it does not know as it came. */"
                    )
                types_content += f"\nexport type {name} = {' | '.join(variant_names)};\n"
                emitted_typescript_named_types.add(name)
                return
        external_variants = (
            _one_of_external_tagged_variants(schema)
            if name
            in {
                "MemberBuildRejection",
                "BridgeRejectionCause",
                "WireFlowTurnOutcome",
                "PeerDeliveryOutcome",
                "WireLiveResponseFailureStatus",
            }
            else None
        )
        if external_variants is not None:
            union_members: list[str] = []
            for kind, tag, payload_schema in external_variants:
                if kind == "unit":
                    union_members.append(json.dumps(tag))
                    continue
                assert isinstance(payload_schema, dict)
                variant_name = f"{name}{_pascal_case(tag)}"
                payload_name = f"{variant_name}Payload"
                payload_properties = payload_schema.get("properties", {})
                payload_required = set(payload_schema.get("required", []) or [])
                types_content += f"\nexport interface {payload_name} {{\n"
                for field_name, field_schema in payload_properties.items():
                    field_type, optional_by_type = _typescript_type_from_schema(
                        schema_root,
                        field_schema,
                        local_defs,
                    )
                    optional = (
                        "?"
                        if field_name not in payload_required or optional_by_type
                        else ""
                    )
                    types_content += f"  {field_name}{optional}: {field_type};\n"
                types_content += "}\n"
                types_content += f"\nexport interface {variant_name} {{\n"
                types_content += f"  {tag}: {payload_name};\n"
                types_content += "}\n"
                emitted_typescript_named_types.update((payload_name, variant_name))
                union_members.append(variant_name)
            types_content += f"\nexport type {name} = {' | '.join(union_members)};\n"
            emitted_typescript_named_types.add(name)
            return
        alias_type, _ = _typescript_type_from_schema(schema_root, schema, local_defs)
        types_content += f"\nexport type {name} = {alias_type};\n"
        emitted_typescript_named_types.add(name)

    if result_settlement is not None:
        root, _, dependencies = result_settlement
        for name in dependencies:
            if "properties" in _lookup_named_schema(root, name):
                append_typescript_interface(name, root)
            else:
                append_typescript_alias(name, root)

    for name in AUTH_PRINCIPAL_ALIAS_TYPES:
        append_typescript_alias(name, wire_schema)
    for name in AUTH_PRINCIPAL_OBJECT_TYPES:
        append_typescript_contract_interface(name)
    for name in MCP_CONFIG_HELPER_TYPES:
        append_typescript_contract_interface(name)
    types_content += (
        "\nexport type McpServerConfig =\n"
        "  | ({ name: string; connect_timeout_secs?: number; tool_names?: Record<string, string> } & McpStdioConfig)\n"
        "  | ({ name: string; connect_timeout_secs?: number; tool_names?: Record<string, string> } & McpHttpConfig);\n"
    )
    for name in MCP_LIVE_CONTRACT_TYPES:
        append_typescript_contract_interface(name)
    for name in SKILL_LIST_RPC_CONTRACT_ALIAS_TYPES:
        append_typescript_alias(name, wire_schema)
    for name in TOOL_IDENTITY_ALIAS_TYPES:
        append_typescript_alias(name, wire_schema)
    for name in SKILL_LIST_RPC_CONTRACT_HELPER_TYPES:
        append_typescript_contract_interface(name)
    # FIX-9: typed wire mirrors for `ConfigWriteResult.live_propagation`,
    # emitted before the K20 catalog loop so the field references them as named
    # typed shapes. Reason discriminators are `oneOf` unions (aliases); the
    # per-channel rows and the report are interfaces. Reason-first ordering.
    append_typescript_alias("WireLiveHotSwapSkipReason", wire_schema)
    append_typescript_alias("WireLiveChannelRefreshFailure", wire_schema)
    append_typescript_alias("WireLiveChannelCloseFailure", wire_schema)
    append_typescript_interface("WireLiveHotSwapSkip", wire_schema)
    append_typescript_interface("WireLiveSwapFailure", wire_schema)
    append_typescript_interface("WireLiveRefreshFailure", wire_schema)
    append_typescript_interface("WireLiveCloseFailure", wire_schema)
    append_typescript_interface("WireLiveConfigPropagationReport", wire_schema)
    for name in K20_CATALOG_CONTRACT_TYPES:
        append_typescript_contract_interface(name)
    append_typescript_alias("ConfigSetParams", wire_schema)
    # Auth target unions reference the MCP and connector targets by name.
    append_typescript_interface("WireMcpAuthTarget", wire_schema)
    append_typescript_interface("WireMcpAuthAttempt", wire_schema)
    append_typescript_interface("WireConnectorSlot", wire_schema)
    append_typescript_alias("WireConnectorAccountSelection", wire_schema)
    append_typescript_interface("WireConnectorAuthTarget", wire_schema)
    append_typescript_interface("WireConnectorVerifiedAccount", wire_schema)
    append_typescript_alias("WireScopeEvidence", wire_schema)
    append_typescript_alias("WireAuthErrorReason", wire_schema)
    append_typescript_alias("WireAuthErrorDetail", wire_schema)
    append_typescript_interface("WireAuthErrorData", wire_schema)
    append_typescript_interface("WireAuthErrorBody", wire_schema)
    for name in PUBLIC_RPC_CATALOG_ALIAS_TYPES:
        for dependency in PUBLIC_RPC_CATALOG_ALIAS_OBJECT_DEPENDENCIES.get(name, ()):
            append_typescript_contract_interface(dependency)
        alias_root = params_schema if name in PARAMS_UNION_ALIAS_TYPES else wire_schema
        append_typescript_alias(name, alias_root)
    for name in PUBLIC_RPC_CATALOG_OBJECT_TYPES:
        append_typescript_contract_interface(name)
    for name in JOBS_RPC_CONTRACT_ALIAS_TYPES:
        append_typescript_alias(name, wire_schema)
    for name in JOBS_RPC_CONTRACT_HELPER_TYPES:
        append_typescript_contract_interface(name)
    for name in JOBS_RPC_CONTRACT_TYPES:
        append_typescript_contract_interface(name)
    append_typescript_interface("MobWireParams", params_schema)
    append_typescript_interface("MobUnwireParams", params_schema)
    for name in MOB_RPC_CONTRACT_TYPES:
        if name not in MOB_RPC_CONTRACT_ALIAS_TYPES:
            append_typescript_contract_interface(name)
    for name in MOB_RPC_CONTRACT_HELPER_TYPES:
        append_typescript_contract_interface(name)
    for name in WORKGRAPH_RPC_CONTRACT_TYPES:
        append_typescript_contract_interface(name)
    for name in WORKGRAPH_RPC_CONTRACT_HELPER_TYPES:
        append_typescript_contract_interface(name)
    # K21: emit the inline-object promotions as named generated types.
    for name in params_promotion["minted"]:
        append_typescript_interface(name, params_schema)
    for name in wire_promotion["minted"]:
        append_typescript_interface(name, wire_schema)
    for name in COMMS_SESSION_STREAM_RPC_CONTRACT_TYPES:
        append_typescript_contract_interface(name)
    for name in BRIDGE_NESTED_CONTRACT_TYPES:
        append_typescript_contract_interface(name)
    for name in BRIDGE_NESTED_ALIAS_TYPES:
        append_typescript_alias(name, wire_schema)
    for name in BRIDGE_REJECTION_NESTED_ALIAS_TYPES:
        append_typescript_alias(name, wire_schema)
    for name in BRIDGE_REJECTION_NESTED_CONTRACT_TYPES:
        append_typescript_contract_interface(name)
    for name in SYSTEM_NOTICE_NESTED_ALIAS_TYPES:
        append_typescript_alias(name, wire_schema)
    for name in SYSTEM_NOTICE_NESTED_CONTRACT_TYPES:
        append_typescript_contract_interface(name)
    append_typescript_interface("ScheduleIdParams", params_schema)
    append_typescript_interface("ListSchedulesParams", params_schema)
    append_typescript_interface("ScheduleOccurrencesParams", params_schema)
    append_typescript_interface("UpdateScheduleParams", params_schema)
    append_typescript_alias("WireContentBlock", wire_schema)
    append_typescript_alias("WireContentInput", wire_schema)
    for name in MOB_RPC_CONTRACT_ALIAS_TYPES:
        append_typescript_alias(name, wire_schema)

    def append_typescript_tolerant_status_word(name: str) -> None:
        """A status word whose vocabulary may grow: the known words beside
        any other string (see WORKGRAPH_TOLERANT_STATUS_WORD_TYPES)."""
        nonlocal types_content
        if name in emitted_typescript_named_types:
            return
        schema = _lookup_named_schema(wire_schema, name)
        values = _flat_string_enum_values(schema)
        if values is None:
            raise KeyError(f"{name} is no flat string vocabulary: it cannot be a tolerant status word")
        emitted_typescript_alias_schemas[name] = _canonical_schema_key(
            _schema_root_with_local_defs(wire_schema, schema), schema
        )
        known = " | ".join(json.dumps(v) for v in values)
        types_content += (
            "\n/** A status word: the values listed are the ones this version knows, and a reader keeps any other word as it is. */\n"
            f"export type {name} = {known} | (string & {{}});\n"
        )
        emitted_typescript_named_types.add(name)

    for name in WORKGRAPH_RPC_CONTRACT_ALIAS_TYPES:
        if name in WORKGRAPH_TOLERANT_STATUS_WORD_TYPES:
            append_typescript_tolerant_status_word(name)
            continue
        # An alias only a request carries lives in the params root.
        alias_root = (
            wire_schema if _lookup_named_schema(wire_schema, name) else params_schema
        )
        append_typescript_alias(name, alias_root)
    # Row #256: emit the WorkGraph status/priority closed unions as named
    # generated types so the hand-authored sdks/typescript/src/types.ts stops
    # re-declaring them. Derived from the WorkItem schema's closed enums. Also
    # emit runtime const arrays so the work-item parser validates against the
    # generated inventory instead of an inline hand list.
    status_values = _workitem_enum(schemas, "status")
    priority_values = _workitem_enum(schemas, "priority")
    status_items = ", ".join(json.dumps(v) for v in status_values)
    priority_items = ", ".join(json.dumps(v) for v in priority_values)
    types_content += f"\nexport const WORK_GRAPH_STATUSES = [{status_items}] as const;\n"
    types_content += "export type WorkGraphStatus = typeof WORK_GRAPH_STATUSES[number];\n"
    types_content += f"\nexport const WORK_GRAPH_PRIORITIES = [{priority_items}] as const;\n"
    types_content += "export type WorkGraphPriority = typeof WORK_GRAPH_PRIORITIES[number];\n"
    # Work orders: runtime const arrays of the vocabularies the hand-written
    # reader (`src/work-orders.ts`) checks against, so it lists no value by
    # hand. States, kinds and refusal codes are closed there; the ledger
    # entry's kinds and the values of `carried` are tolerant.
    work_order_vocabularies = _work_order_vocabularies(schemas)
    for const_name, label in (
        ("WORK_ORDER_STATES", "states"),
        ("WORK_ORDER_KINDS", "kinds"),
        ("WORK_ORDER_EVENT_KINDS", "event_kinds"),
        ("WORK_ORDER_CARRIED", "carried"),
        ("WORK_ORDER_REFUSAL_CODES", "refusal_codes"),
    ):
        items = ", ".join(json.dumps(v) for v in work_order_vocabularies[label])
        types_content += f"\nexport const {const_name} = [{items}] as const;\n"
    types_content += (
        "export type WorkOrderRefusalCode = typeof WORK_ORDER_REFUSAL_CODES[number];\n"
    )
    # The responsibility register: runtime const arrays of the vocabularies
    # the hand-written reader (`src/work-register.ts`) holds closed, so it
    # lists no value by hand.
    work_register_vocabularies = _work_register_vocabularies(schemas)
    for const_name, label in (
        ("WORK_REGISTER_STEPS", "steps"),
        ("WORK_REGISTER_ROLES", "roles"),
        ("WORK_PARTICIPANT_ROLES", "participant_roles"),
        ("WORK_RESPONSIBILITY_STATES", "responsibility_states"),
        ("WORK_PROPOSAL_STATES", "proposal_states"),
        ("WORK_RULING_STATES", "ruling_states"),
        ("WORK_VERDICTS", "verdicts"),
        ("WORK_DECISION_STRENGTHS", "decision_strengths"),
        ("WORK_DECISION_CERTAINTIES", "decision_certainties"),
        ("WORK_DECISION_DURATIONS", "decision_durations"),
        ("WORK_REGISTER_REFUSAL_CODES", "refusal_codes"),
    ):
        items = ", ".join(json.dumps(v) for v in work_register_vocabularies[label])
        types_content += f"\nexport const {const_name} = [{items}] as const;\n"
    types_content += (
        "export type WorkRegisterRefusalCode = typeof WORK_REGISTER_REFUSAL_CODES[number];\n"
    )
    # WorkGraph read parity: emit the event-kind closed union as a runtime
    # const array so the hand-authored event parser validates against the
    # generated inventory instead of an inline hand list. The type itself is
    # generated via the `WorkGraphEventKind` alias above.
    event_kind_items = ", ".join(
        json.dumps(v) for v in _workgraph_event_kind_enum(schemas)
    )
    types_content += f"\nexport const WORK_GRAPH_EVENT_KINDS = [{event_kind_items}] as const;\n"
    append_typescript_alias("McpLiveOperation", wire_schema)
    append_typescript_alias("McpLiveOpStatus", wire_schema)
    for name in MCP_CONFIG_ALIAS_TYPES:
        root_schema = params_schema if _lookup_named_schema(params_schema, name) else wire_schema
        append_typescript_alias(name, root_schema)
    append_typescript_alias("MobPeerTarget", wire_schema)
    append_typescript_alias("WireHandlingMode", wire_schema)
    append_typescript_alias("WireRenderClass", wire_schema)
    append_typescript_alias("WireRenderSalience", wire_schema)
    append_typescript_alias("WireRuntimeState", wire_schema)
    append_typescript_alias("RealtimeTurningMode", wire_schema)
    append_typescript_alias("RealtimeInputKind", wire_schema)
    append_typescript_alias("RealtimeOutputKind", wire_schema)
    append_typescript_alias("RealtimeInputChunk", wire_schema)
    append_typescript_alias("RuntimeAcceptOutcomeType", wire_schema)
    append_typescript_alias("WireInputLifecycleState", wire_schema)
    append_typescript_alias("WireStopReason", wire_schema)
    append_typescript_alias("WireToolResultContent", wire_schema)
    append_typescript_alias("WireModelTier", schemas.get("models", {}))
    append_typescript_alias("CommsCommandRequest", wire_schema)
    for name in COMMS_SESSION_STREAM_RPC_CONTRACT_ALIAS_TYPES:
        root_schema = params_schema if isinstance(params_schema.get(name), dict) else wire_schema
        append_typescript_alias(name, root_schema)
    append_typescript_interface("WireRenderMetadata", wire_schema)
    append_typescript_alias("WireTrustedPeerIdentity", wire_schema)
    append_typescript_interface("WireTrustedPeerSpec", wire_schema)
    append_typescript_interface("MobWireResult", wire_schema)
    append_typescript_interface("MobUnwireResult", wire_schema)
    append_typescript_interface("RuntimeStateResult", runtime_state_result_root)
    append_typescript_interface("RealtimeAudioFormat", wire_schema)
    append_typescript_interface("RealtimeCapabilities", wire_schema)
    append_typescript_interface("RealtimeTextChunk", wire_schema)
    append_typescript_interface("RealtimeAudioChunk", wire_schema)
    append_typescript_interface("RealtimeVideoChunk", wire_schema)
    append_typescript_interface("RealtimeImageChunk", wire_schema)
    append_typescript_interface("LiveOpenParams", wire_schema)
    # CC5/CC6: typed wire mirrors emitted before `LiveOpenResult` so the
    # generated interface references them as named typed shapes (interface
    # for the bool matrix, discriminated union on `mode` for continuity).
    append_typescript_interface("WireLiveChannelCapabilities", wire_schema)
    append_typescript_alias("WireLiveContinuityMode", wire_schema)
    # G8 (P2): typed wire mirror for `LiveOpenResult.transport`
    # (discriminated union on `transport`).
    append_typescript_alias("WireLiveTransportBootstrap", wire_schema)
    append_typescript_alias("WireLiveOpenAdvisory", wire_schema)
    append_typescript_interface("LiveOpenResult", wire_schema)
    append_typescript_interface("LiveWebrtcAnswerParams", wire_schema)
    append_typescript_interface("LiveWebrtcAnswerResult", wire_schema)
    append_typescript_interface("LiveChannelParams", wire_schema)
    append_typescript_interface("WireLiveProviderInputLatencyReading", wire_schema)
    append_typescript_interface("WireLiveProviderInputLatency", wire_schema)
    append_typescript_interface("LiveStatusResult", wire_schema)
    append_typescript_interface("LiveAssistantOutputAvailableParams", wire_schema)
    append_typescript_interface("LiveMediaHealthRequestedParams", wire_schema)
    append_typescript_alias("LiveAssistantPlaybackHint", wire_schema)
    append_typescript_interface("LiveAssistantPlaybackHintParams", wire_schema)
    append_typescript_interface("LiveMediaHealthParams", wire_schema)
    append_typescript_alias("LiveMediaHealthVerdict", wire_schema)
    append_typescript_interface("LiveMediaHealthResult", wire_schema)
    append_typescript_interface("LiveSendInputParams", wire_schema)
    append_typescript_interface("LiveSendInputErrorData", wire_schema)
    append_typescript_interface("LiveTruncateParams", wire_schema)
    append_typescript_interface("LivePlaybackCompleteParams", wire_schema)
    # G9 (P2): typed wire mirror for `LiveCommitInputParams.response_modality`
    # (discriminated union on `modality`), then the params interface that
    # references it.
    append_typescript_alias("WireLiveResponseModality", wire_schema)
    append_typescript_interface("LiveCommitInputParams", wire_schema)
    # R4-5 (P3): typed wire mirror for `live/refresh`. `LiveRefreshStatus` is
    # a tagged union (alias) because the schema is a `oneOf` discriminated
    # on `status`; `LiveRefreshResult` is the wrapping interface that carries
    # the typed status discriminator.
    append_typescript_alias("LiveRefreshStatus", wire_schema)
    append_typescript_interface("LiveRefreshResult", wire_schema)
    append_typescript_alias("LiveCloseStatus", wire_schema)
    append_typescript_interface("LiveCloseResult", wire_schema)
    append_typescript_alias("LiveSendInputStatus", wire_schema)
    append_typescript_interface("LiveSendInputResult", wire_schema)
    append_typescript_alias("LiveCommitInputStatus", wire_schema)
    append_typescript_interface("LiveCommitInputResult", wire_schema)
    append_typescript_alias("LiveInterruptStatus", wire_schema)
    append_typescript_interface("LiveInterruptResult", wire_schema)
    append_typescript_alias("LiveTruncateStatus", wire_schema)
    append_typescript_interface("LiveTruncateResult", wire_schema)
    append_typescript_alias("LivePlaybackCompleteStatus", wire_schema)
    append_typescript_interface("LivePlaybackCompleteResult", wire_schema)
    append_typescript_alias("LiveInputChunkWire", wire_schema)
    # FIX-SDK-OBS: typed adapter observation discriminated unions. Aliases
    # because each is a serde-tagged enum. `RealtimeTranscriptEvent` is
    # referenced by the `realtime_transcript` variant payload — it is
    # auto-promoted by the `Realtime*` allowlist but the alias must be
    # emitted explicitly for the generated TypeScript / Python references
    # to resolve.
    append_typescript_alias("RealtimeTranscriptEvent", wire_schema)
    append_typescript_alias("RealtimeTranscriptRole", wire_schema)
    append_typescript_alias("WireLiveDegradationReason", wire_schema)
    append_typescript_alias("WireLiveCloseReason", wire_schema)
    append_typescript_alias("WireLiveAdapterStatus", wire_schema)
    # R7-2 (P2): typed wire mirror for `WireLiveAdapterErrorCode::ConfigRejected.reason`.
    # Emit the named alias before `WireLiveAdapterErrorCode` so the generated
    # `config_rejected` variant references the typed union by name.
    append_typescript_alias("WireLiveConfigRejectionReason", wire_schema)
    append_typescript_alias("WireLiveAdapterErrorCode", wire_schema)
    # #1883: typed `turn_failed.failure`, emitted before
    # `WireLiveAdapterObservation` so its variant references them by name.
    append_typescript_alias("WireLiveResponseFailureStatus", wire_schema)
    append_typescript_interface("WireLiveResponseFailure", wire_schema)
    append_typescript_alias("WireLiveAdapterObservation", wire_schema)
    append_typescript_interface("RuntimeAcceptResult", wire_schema)
    append_typescript_interface("WireInputStateHistoryEntry", wire_schema)
    append_typescript_interface("WireInputState", wire_schema)
    append_typescript_interface("ScheduleListResult", wire_schema)
    append_typescript_interface("ScheduleOccurrencesResult", wire_schema)
    append_typescript_interface("WireResolvedModelCapabilities", schemas.get("models", {}))
    append_typescript_interface("WireSessionInfo", wire_schema)
    append_typescript_interface("WireSessionSummary", wire_schema)
    append_typescript_interface("ContractVersion", wire_schema)
    append_typescript_interface("CatalogModelEntry", schemas.get("models", {}))
    append_typescript_interface("ProviderCatalog", schemas.get("models", {}))
    append_typescript_interface("ModelsCatalogResponse", schemas.get("models", {}))
    append_typescript_interface("WireModelProfile", schemas.get("models", {}))
    append_typescript_interface("WireAssistantImageRef", wire_schema)
    append_typescript_interface("WireGenerateImageRequest", wire_schema)
    append_typescript_interface("WireGenerateImageExecutionPlan", wire_schema)
    append_typescript_interface("WireImageGenerationToolResult", wire_schema)

    # Phase 4c — auth-binding wire types.
    append_typescript_interface("WireAuthBindingRef", wire_schema)
    append_typescript_interface("WireBackendProfile", wire_schema)
    append_typescript_interface("WireAuthProfile", wire_schema)
    append_typescript_interface("WireProviderBinding", wire_schema)
    append_typescript_interface("WireRealmConnectionSet", wire_schema)
    append_typescript_interface("WireBindingIdentity", wire_schema)
    append_typescript_interface("WireAuthProfileCreated", wire_schema)
    append_typescript_interface("WireAuthProfileDetail", wire_schema)
    append_typescript_interface("WireAuthProfileCleared", wire_schema)
    append_typescript_interface("WireMcpAuthTarget", wire_schema)
    append_typescript_interface("WireMcpAuthStatus", wire_schema)
    append_typescript_alias("WireLoginStart", wire_schema)
    append_typescript_alias("WireLoginReady", wire_schema)
    append_typescript_interface("WireDeviceStart", wire_schema)
    append_typescript_interface("WireRealmSummary", wire_schema)
    append_typescript_interface("WireRealmList", wire_schema)
    append_typescript_interface("WireAuthProfilesList", wire_schema)
    append_typescript_interface("WireAuthStatus", wire_schema)
    append_typescript_interface("WireAuthStatusDetail", wire_schema)
    append_typescript_alias("WireAuthError", wire_schema)
    # R8 (P2): emit `WireProvider` string-enum alias.
    append_typescript_alias("WireProvider", wire_schema)
    # R7-1 (P2): emit `WireTranscriptSource` alias before `WireAssistantBlock`
    # so the generated `Transcript` variant references the typed `kind`-tagged
    # union by name.
    append_typescript_alias("WireProviderMeta", wire_schema)
    append_typescript_alias("WireTranscriptSource", wire_schema)
    append_typescript_alias("WireAssistantBlock", wire_schema)
    for name in _named_schema_dependency_order(
        params_schema,
        SESSION_TRANSCRIPT_SCHEMA_ROOTS,
    ):
        schema = _lookup_named_schema(params_schema, name)
        if _is_plain_object_schema(schema):
            append_typescript_interface(name, params_schema)
        else:
            append_typescript_alias(name, params_schema)
    append_typescript_alias("WireImageOperationPhase", wire_schema)
    wire_session_message_schema = _lookup_named_schema(
        wire_schema, "WireSessionMessage"
    )
    wire_session_message_root = _schema_root_with_local_defs(
        wire_schema, wire_session_message_schema
    )
    system_notice_root = dict(wire_session_message_root)
    system_notice_schema = dict(
        _lookup_named_schema(wire_session_message_root, "SystemNoticeBlock")
    )
    system_notice_schema["$defs"] = wire_session_message_schema.get("$defs", {})
    system_notice_root["SystemNoticeBlock"] = system_notice_schema
    append_typescript_alias("SystemNoticeBlock", system_notice_root)
    # `WireSessionMessage::BlockAssistant.realtime_origin` references the
    # auto-promoted `Realtime*` def by name; emit it and the named defs it
    # references so every reference resolves.
    append_typescript_alias("SessionId", wire_session_message_root)
    append_typescript_alias("LiveChannelId", wire_session_message_root)
    append_typescript_interface("LiveContextObservationId", wire_session_message_root)
    append_typescript_interface("RealtimeMessageOrigin", wire_session_message_root)
    append_typescript_alias("WireSessionMessage", wire_schema)
    append_typescript_alias("WireHistoryRow", wire_schema)

    # K21: fail-closed wire parsers for the workgraph read types (the
    # `parseInitResult` precedent from the web emission, applied to the
    # contract types the SDK wrappers consume).
    parser_blocks: list[str] = []
    for name, kind in parser_closure.items():
        schema = _lookup_named_schema(wire_schema, name)
        schema_root = _schema_root_with_local_defs(wire_schema, schema)
        if kind == "struct":
            parser_blocks.append(
                _typescript_struct_parser(name, schema_root, schema, parser_closure)
            )
        else:
            parser_blocks.append(
                _typescript_alias_parser(name, kind, schema_root, schema, parser_closure)
            )
    types_content += "\n" + "\n".join(parser_blocks)

    _write_generated(output_dir / "types.ts", types_content)

    # Generate errors
    errors_content = "// Generated error types for Meerkat SDK\n\n"
    errors_content += _typescript_multi_host_error_types(schemas) + "\n"
    errors_content += "export class MeerkatError extends Error {\n"
    errors_content += "  constructor(\n"
    errors_content += "    public readonly code: string,\n"
    errors_content += "    message: string,\n"
    errors_content += "    public readonly details?: unknown,\n"
    errors_content += "    public readonly capabilityHint?: { capability_id: string; message: string },\n"
    errors_content += "  ) {\n"
    errors_content += "    super(message);\n"
    errors_content += "    this.name = 'MeerkatError';\n"
    errors_content += "  }\n"
    errors_content += "}\n\n"

    errors_content += "export class CapabilityUnavailableError extends MeerkatError {\n"
    errors_content += "  constructor(code: string, message: string, details?: unknown, capabilityHint?: { capability_id: string; message: string }) {\n"
    errors_content += "    super(code, message, details, capabilityHint);\n"
    errors_content += "    this.name = 'CapabilityUnavailableError';\n"
    errors_content += "  }\n"
    errors_content += "}\n\n"

    errors_content += "export class SessionNotFoundError extends MeerkatError {\n"
    errors_content += "  constructor(code: string, message: string) {\n"
    errors_content += "    super(code, message);\n"
    errors_content += "    this.name = 'SessionNotFoundError';\n"
    errors_content += "  }\n"
    errors_content += "}\n\n"

    errors_content += "export class SkillNotFoundError extends MeerkatError {\n"
    errors_content += "  constructor(code: string, message: string) {\n"
    errors_content += "    super(code, message);\n"
    errors_content += "    this.name = 'SkillNotFoundError';\n"
    errors_content += "  }\n"
    errors_content += "}\n\n"

    errors_content += _typescript_multi_host_error_factories(schemas)

    _write_generated(output_dir / "errors.ts", errors_content)

    # Index file
    index_content = (
        "// Generated exports\n"
        "export * from './types.js';\n"
        "export * from './errors.js';\n"
        "export * from './events.js';\n"
        "export * from './event_types.js';\n"
        "export * from './version_compat.js';\n"
    )
    _write_generated(output_dir / "index.ts", index_content)


def generate_typescript_rpc_contracts(schemas: dict, output_dir: Path) -> None:
    """Emit the catalog-owned method-to-params/result type map.

    The client transport is generic over this map, so every literal RPC send
    site is checked against the generated wire contract at the actual request
    boundary. This is deliberately stronger than requiring a generated type
    name to appear somewhere inside the enclosing wrapper.
    """
    methods = schemas.get("rpc-methods", {}).get("methods")
    if not isinstance(methods, list):
        raise KeyError("rpc-methods.json must contain a methods array")

    generated_text = (output_dir / "types.ts").read_text()
    generated_names = set(
        re.findall(
            r"\bexport (?:interface|type|enum|class) ([A-Za-z_$][\w$]*)\b",
            generated_text,
        )
    )
    referenced: set[str] = set()

    def render_type(type_ref: Any, *, params: bool) -> str:
        if not type_ref:
            return "Record<string, never>" if params else "Record<string, unknown>"
        rendered: list[str] = []
        for part in str(type_ref).split("|"):
            name = part.strip()
            if not name or name == "Value" or name not in generated_names:
                rendered.append("Record<string, unknown>" if params else "unknown")
            else:
                referenced.add(name)
                rendered.append(name)
        joined = " | ".join(rendered)
        if not params and joined != "unknown":
            return f"({joined}) & Record<string, unknown>"
        return joined

    entries: list[tuple[str, str, str]] = []
    for method in methods:
        if not isinstance(method, dict) or not isinstance(method.get("name"), str):
            raise KeyError("rpc-methods.json contains an invalid method entry")
        entries.append(
            (
                method["name"],
                render_type(method.get("params_type"), params=True),
                render_type(method.get("result_type"), params=False),
            )
        )

    lines = [
        "// Generated RPC method contracts for @rkat/sdk.",
        "// Source: artifacts/schemas/rpc-methods.json",
    ]
    if referenced:
        lines.append("import type {")
        lines.extend(f"  {name}," for name in sorted(referenced))
        lines.extend(["} from \"./types.js\";", ""])
    lines.append("export interface RpcMethodContracts {")
    for method, params_type, result_type in entries:
        lines.append(f"  {json.dumps(method)}: {{")
        lines.append(f"    params: {params_type};")
        lines.append(f"    result: {result_type};")
        lines.append("  };")
    lines.extend(
        [
            "}",
            "",
            "export type RpcMethodName = keyof RpcMethodContracts;",
            "export type RpcMethodParams<M extends RpcMethodName> =",
            "  RpcMethodContracts[M][\"params\"];",
            "export type RpcMethodResult<M extends RpcMethodName> =",
            "  RpcMethodContracts[M][\"result\"];",
            "",
        ]
    )
    _write_generated(output_dir / "rpc_contracts.ts", "\n".join(lines))


def generate_python_rpc_contracts(schemas: dict, output_dir: Path) -> None:
    """Emit catalog-owned overloads for the Python transport boundary."""
    methods = schemas.get("rpc-methods", {}).get("methods")
    if not isinstance(methods, list):
        raise KeyError("rpc-methods.json must contain a methods array")

    generated_text = (output_dir / "types.py").read_text()
    generated_names = set(
        re.findall(r"^class ([A-Za-z_][A-Za-z0-9_]*)", generated_text, re.MULTILINE)
    )
    generated_names.update(
        re.findall(
            r"^([A-Za-z_][A-Za-z0-9_]*)\s*(?::\s*[^=\n]+)?=",
            generated_text,
            re.MULTILINE,
        )
    )
    referenced: set[str] = set()

    def render_type(type_ref: Any, *, params: bool) -> str:
        if not type_ref:
            return "dict[str, Any]"
        rendered: list[str] = []
        for part in str(type_ref).split("|"):
            name = part.strip()
            if not name or name == "Value" or name not in generated_names:
                rendered.append("dict[str, Any]" if params else "Any")
            else:
                referenced.add(name)
                rendered.append(name)
        return " | ".join(rendered)

    entries: list[tuple[str, str, str]] = []
    for method in methods:
        if not isinstance(method, dict) or not isinstance(method.get("name"), str):
            raise KeyError("rpc-methods.json contains an invalid method entry")
        entries.append(
            (
                method["name"],
                render_type(method.get("params_type"), params=True),
                render_type(method.get("result_type"), params=False),
            )
        )

    lines = [
        '\"\"\"Generated RPC method contracts for meerkat-sdk.',
        "",
        "Source: artifacts/schemas/rpc-methods.json",
        '\"\"\"',
        "",
        "from __future__ import annotations",
        "",
        "from collections.abc import Awaitable",
        "from typing import Any, Literal, Protocol, overload",
    ]
    if referenced:
        lines.extend(["", "from .types import ("])
        lines.extend(f"    {name}," for name in sorted(referenced))
        lines.append(")")
    lines.extend(["", "", "class RpcRequest(Protocol):"])
    for method, params_type, result_type in entries:
        lines.extend(
            [
                "    @overload",
                "    def __call__(",
                "        self,",
                f"        method: Literal[{json.dumps(method)}],",
                f"        params: {params_type},",
                "        /,",
                f"    ) -> Awaitable[{result_type}]: ...",
                "",
            ]
        )
    _write_generated(output_dir / "rpc_contracts.py", "\n".join(lines))

def _web_events_ts_type(root: dict[str, Any], schema: Any) -> str:
    if schema is True:
        return "unknown"
    if schema is False or not isinstance(schema, dict):
        return "unknown"
    if "const" in schema:
        return json.dumps(schema["const"])
    if "$ref" in schema and ("properties" in schema or "required" in schema):
        # Schemars attaches event discriminators beside a payload reference.
        # Resolve that overlay while keeping ordinary named references intact.
        schema = _merge_ref_variant(root, schema)
    if "$ref" in schema:
        ref_name = _resolve_schema_ref_name(str(schema["$ref"]))
        if ref_name:
            return ref_name
        return "unknown"
    if "enum" in schema and isinstance(schema["enum"], list):
        return " | ".join(json.dumps(value) for value in schema["enum"])
    for key in ("anyOf", "oneOf"):
        variants = schema.get(key)
        if isinstance(variants, list) and variants:
            variant_types: list[str] = []
            for variant in variants:
                inner = _web_events_ts_type(root, variant)
                if inner not in variant_types:
                    variant_types.append(inner)
            return " | ".join(variant_types) if variant_types else "unknown"

    schema_type = schema.get("type")
    if isinstance(schema_type, list):
        non_null = [item for item in schema_type if item != "null"]
        if not non_null:
            return "null"
        if len(non_null) == 1:
            base = _web_events_ts_type(root, {**schema, "type": non_null[0]})
            return f"{base} | null" if "null" in schema_type else base
        variant_types: list[str] = []
        for item in non_null:
            inner = _web_events_ts_type(root, {**schema, "type": item})
            if inner not in variant_types:
                variant_types.append(inner)
        if "null" in schema_type and "null" not in variant_types:
            variant_types.append("null")
        return " | ".join(variant_types)

    if schema_type == "string":
        return "string"
    if schema_type in {"integer", "number"}:
        return "number"
    if schema_type == "boolean":
        return "boolean"
    if schema_type == "null":
        return "null"
    if schema_type == "array":
        item_type = _web_events_ts_type(root, schema.get("items"))
        return f"{item_type}[]"
    if schema_type == "object":
        properties = schema.get("properties")
        required = set(schema.get("required", []))
        if isinstance(properties, dict):
            lines = ["{"]
            for field_name, field_schema in properties.items():
                field_type = _web_events_ts_type(root, field_schema)
                optional = "?" if field_name not in required else ""
                lines.append(f"  {field_name}{optional}: {field_type};")
            additional = schema.get("additionalProperties", False)
            if additional is True:
                lines.append("  [key: string]: unknown;")
            elif isinstance(additional, dict):
                additional_type = _web_events_ts_type(root, additional)
                lines.append(f"  [key: string]: {additional_type};")
            lines.append("}")
            return "\n".join(lines)
        return "Record<string, unknown>"
    return "unknown"


def _event_type_defs(schemas: dict) -> tuple[dict[str, Any], dict[str, Any]]:
    """Return ``(resolution_root, named_defs)`` for the agent-event payloads.

    ``events.json`` repeats the same ``$defs`` under ``AgentEvent`` and
    ``ScopedAgentEvent``. ``ScopedAgentEvent`` is a strict superset: it adds the
    ``AgentEvent`` union itself plus ``StreamScopeFrame``, and every shared body
    is byte-identical to its ``AgentEvent`` twin. It is therefore the single
    authority for "every named event payload type".

    This one helper feeds the Python, TypeScript and web emitters, and
    ``scripts/verify_sdk_event_inventory.py`` asserts the same union. Deriving
    generator and gate from one rule is deliberate: the defect this closes was a
    gate that passed because it checked event *names* while no SDK emitted the
    corresponding *types*.
    """

    events_schema = schemas.get("events", {})
    merged: dict[str, Any] = {}
    for root_name in ("ScopedAgentEvent", "AgentEvent"):
        root = events_schema.get(root_name, {})
        if not isinstance(root, dict):
            continue
        for name, schema in root.get("$defs", {}).items():
            merged.setdefault(name, schema)
    resolution_root = dict(events_schema.get("ScopedAgentEvent", {}))
    resolution_root["$defs"] = merged
    return resolution_root, merged


def _declared_python_names(path: Path) -> set[str]:
    """Top-level class/assignment names declared by a generated Python module."""

    if not path.is_file():
        return set()
    text = path.read_text()
    return set(re.findall(r"^class\s+(\w+)\s*\(", text, re.M)) | set(
        re.findall(r"^(\w+)\s*=", text, re.M)
    )


def _declared_typescript_names(path: Path) -> set[str]:
    """Exported type names declared by a generated TypeScript module."""

    if not path.is_file():
        return set()
    return set(
        re.findall(
            r"^export\s+(?:interface|type|enum|const)\s+(\w+)",
            path.read_text(),
            re.M,
        )
    )


def _event_type_doc_lines(schema: Any) -> list[str]:
    """Return the description of a named event def as clean text lines."""

    if not isinstance(schema, dict):
        return []
    description = schema.get("description")
    if not isinstance(description, str):
        return []
    return [line.rstrip() for line in description.strip().splitlines()]


def generate_python_event_types(schemas: dict, output_dir: Path) -> None:
    """Emit a typed Python definition for every named agent-event payload.

    The Python SDK previously generated only the *inventory* of event names
    (``event_inventory.py``), so every typed reason enum and payload record the
    runtime publishes -- ``CompactionFailureReason``, ``HookFailureReason``,
    ``LlmRetryPlan`` and the rest -- had no name in the SDK and callers were
    forced to re-declare them by hand against a schema they could not see.
    """

    output_dir.mkdir(parents=True, exist_ok=True)
    root_schema, defs = _event_type_defs(schemas)
    order = _reachable_local_schema_defs(defs, set(defs))
    # Every named def is emitted as its own type below, so a `$ref` must render
    # as that name. `local_defs` is the *inline-me* set for `_python_type_from_schema`;
    # leaving it empty is what keeps `error_class: AgentErrorClass` a reference
    # instead of a re-inlined 25-arm Literal.
    local_defs: set[str] = set()
    # `types.py` already declares part of this set. Re-declaring those names here
    # would give the package two definitions of one contract type and let
    # `from .event_types import *` silently shadow the other. This module is the
    # complement, not a competing copy.
    types_module = output_dir / "types.py"
    if not types_module.is_file():
        raise SystemExit(
            "generate_python_event_types must run after generate_python_types: "
            f"{types_module} does not exist yet. Emitting without it would "
            "re-declare types that module owns and shadow them on star-import."
        )
    already_declared = _declared_python_names(types_module)
    reused = sorted(set(defs) & already_declared)

    lines: list[str] = [
        '"""Generated agent-event payload types for the Meerkat Python SDK.',
        "",
        "Source: artifacts/schemas/events.json (named ``$defs`` of the event roots)",
        "",
        "Every named payload definition in the event schema is emitted here so a",
        "consumer can name the reason enums and payload records the runtime",
        "publishes instead of mirroring them by hand. Coverage is asserted by",
        "``scripts/verify_sdk_event_inventory.py``.",
        '"""',
        "",
        "from __future__ import annotations",
        "",
        "import sys",
        "from typing import Any, Literal, Optional",
        "",
        *PYTHON_TYPED_DICT_IMPORTS.splitlines(),
        "",
    ]
    if reused:
        lines.append("from .types import (  # noqa: F401")
        lines.extend(f"    {name}," for name in reused)
        lines.append(")")
        lines.append("")
    lines.extend(["Value = Any", ""])

    def append_typed_dict(
        type_name: str, variant: dict[str, Any], doc: list[str]
    ) -> None:
        properties = variant.get("properties", {})
        required = set(variant.get("required", []))
        lines.append("")
        lines.append(f"class {type_name}(TypedDict, total=False):")
        if doc:
            lines.append(f'    """{doc[0]}')
            lines.extend(f"    {line}" if line else "" for line in doc[1:])
            lines.append('    """')
        if not properties:
            lines.append("    pass")
        for field_name, field_schema in properties.items():
            field_type, optional_by_shape = _python_type_from_schema(
                root_schema, field_schema, local_defs
            )
            if field_name in required and not optional_by_shape:
                annotation = f"Required[{field_type}]"
            else:
                annotation = f"NotRequired[{field_type}]"
            lines.append(f"    {_python_identifier(field_name)}: {annotation}")
        lines.append("")

    for name in order:
        if name in already_declared:
            continue
        schema = defs[name]
        doc_lines = _event_type_doc_lines(schema)
        properties = schema.get("properties", {}) if isinstance(schema, dict) else {}
        tagged = _one_of_typed_dict_variants(root_schema, schema)
        if tagged is not None:
            # Externally/internally tagged union: Python has no anonymous record
            # type, so each arm becomes a named TypedDict and the alias unions
            # them. This is the shape `generate_python_types` already uses for
            # tagged wire enums, so the reason enums read the same in both files.
            discriminator, arms = tagged
            minted = [
                _typed_dict_variant_name(name, value, disambiguate=False)
                for value, _ in arms
            ]
            if len(set(minted)) != len(minted):
                minted = [
                    _typed_dict_variant_name(
                        name,
                        value,
                        discriminator=discriminator,
                        variant=variant,
                        disambiguate=True,
                    )
                    for value, variant in arms
                ]
            for arm_name, (_, variant) in zip(minted, arms, strict=True):
                append_typed_dict(arm_name, variant, _event_type_doc_lines(variant))
            lines.append("")
            for line in doc_lines:
                lines.append(f"# {line}" if line else "#")
            lines.append(f"{name} = {' | '.join(minted)}")
            lines.append("")
        elif _is_plain_object_schema(schema) and properties:
            append_typed_dict(name, schema, doc_lines)
        else:
            alias, _ = _python_type_from_schema(root_schema, schema, local_defs)
            lines.append("")
            for line in doc_lines:
                lines.append(f"# {line}" if line else "#")
            lines.append(f"{name} = {alias}")
            lines.append("")

    _write_generated(output_dir / "event_types.py", "\n".join(lines).rstrip() + "\n")


def generate_typescript_event_types(schemas: dict, output_dir: Path) -> None:
    """Emit a typed TypeScript definition for every named agent-event payload.

    The TypeScript SDK generated only ``KNOWN_AGENT_EVENT_TYPES``; the payload
    and reason types the web SDK has always emitted were absent here. This is
    the same emission the web SDK gets, from the same schema authority.
    """

    output_dir.mkdir(parents=True, exist_ok=True)
    root_schema, defs = _event_type_defs(schemas)
    order = _reachable_local_schema_defs(defs, set(defs))
    # `types.ts` already exports part of this set. Re-declaring those names here
    # would make `export * from './event_types.js'` ambiguous (TS2308), so this
    # module is the complement and re-uses the existing declarations.
    types_module = output_dir / "types.ts"
    if not types_module.is_file():
        raise SystemExit(
            "generate_typescript_event_types must run after "
            f"generate_typescript_types: {types_module} does not exist yet. "
            "Emitting without it would re-declare exported names and make the "
            "generated index ambiguous (TS2308)."
        )
    already_declared = _declared_typescript_names(types_module)
    reused = sorted(set(defs) & already_declared)

    lines: list[str] = [
        "// Generated agent-event payload types for the Meerkat TypeScript SDK",
        "// Source: artifacts/schemas/events.json (named $defs of the event roots)",
        "//",
        "// Every named payload definition in the event schema is emitted here so a",
        "// consumer can name the reason enums and payload records the runtime",
        "// publishes instead of mirroring them by hand. Coverage is asserted by",
        "// scripts/verify_sdk_event_inventory.py.",
        "",
    ]
    if reused:
        lines.append("import type {")
        lines.extend(f"  {name}," for name in reused)
        lines.append("} from './types.js';")
        lines.append("")

    for name in order:
        if name in already_declared:
            continue
        schema = defs[name]
        doc_lines = _event_type_doc_lines(schema)
        if doc_lines:
            lines.append("/**")
            lines.extend(f" * {line}" if line else " *" for line in doc_lines)
            lines.append(" */")
        # Same emitter the web SDK uses, so the two TypeScript surfaces render
        # identical shapes: tagged unions stay narrowable instead of widening to
        # `Record<string, unknown>`.
        alias_type = _web_events_ts_type(root_schema, schema)
        stripped = alias_type.strip()
        if stripped.startswith("{") and stripped.endswith("}") and " | " not in stripped:
            body = stripped[1:-1].strip()
            lines.append(f"export interface {name} {{")
            if body:
                lines.extend(
                    f"  {line}" if not line.startswith("  ") else line
                    for line in body.splitlines()
                )
            lines.append("}")
        else:
            lines.append(f"export type {name} = {alias_type};")
        lines.append("")

    _write_generated(output_dir / "event_types.ts", "\n".join(lines))


def generate_web_event_types(schemas: dict, output_dir: Path) -> None:
    output_dir.mkdir(parents=True, exist_ok=True)
    events_schema = schemas.get("events", {})
    agent_schema, defs = _event_type_defs(schemas)
    known_event_types = _known_event_types(schemas)
    variants = events_schema.get("AgentEvent", {}).get("oneOf", [])

    def is_simple_object_literal(type_string: str) -> bool:
        stripped = type_string.strip()
        return stripped.startswith("{") and stripped.endswith("}") and " | " not in stripped

    def object_literal_body(type_string: str) -> str:
        stripped = type_string.strip()
        return stripped[1:-1].strip()

    lines: list[str] = [
        "// Generated raw event types for @rkat/web",
        "// Source: artifacts/schemas/events.json",
        "",
    ]

    for def_name, def_schema in defs.items():
        if def_name == "AgentEvent":
            # The discriminated union below is this SDK's `AgentEvent`; emitting
            # the schema def as well would redeclare the name.
            continue
        alias_type = _web_events_ts_type(agent_schema, def_schema)
        if is_simple_object_literal(alias_type):
            lines.append(f"export interface {def_name} {{")
            body = object_literal_body(alias_type)
            if body:
                lines.extend(f"  {line}" if not line.startswith("  ") else line for line in body.splitlines())
            lines.append("}")
        else:
            lines.append(f"export type {def_name} = {alias_type};")
        lines.append("")

    event_interface_names: list[str] = []
    for variant in variants:
        if not isinstance(variant, dict):
            continue
        variant = _merge_ref_variant(agent_schema, variant)
        properties = variant.get("properties", {})
        event_type = (
            properties.get("type", {}).get("const")
            if isinstance(properties.get("type"), dict)
            else None
        )
        if not isinstance(event_type, str):
            continue
        interface_name = f"{_pascal_case(event_type)}Event"
        event_interface_names.append(interface_name)
        lines.append(f"export interface {interface_name} {{")
        required = set(variant.get("required", []))
        for field_name, field_schema in properties.items():
            field_type = _web_events_ts_type(agent_schema, field_schema)
            optional = "?" if field_name not in required else ""
            lines.append(f"  {field_name}{optional}: {field_type};")
        lines.append("}")
        lines.append("")

    if known_event_types:
        known_items = ",\n  ".join(json.dumps(value) for value in known_event_types)
        lines.append("export const KNOWN_AGENT_EVENT_TYPES = [")
        lines.append(f"  {known_items}")
        lines.append("] as const;")
        lines.append("")
        lines.append(
            "export type KnownAgentEventType = typeof KNOWN_AGENT_EVENT_TYPES[number];"
        )
        lines.append("")

    if event_interface_names:
        union = " |\n  ".join(event_interface_names)
        lines.append("export type AgentEvent =")
        lines.append(f"  {union};")
        lines.append("")

    _write_generated(output_dir / "events.ts", "\n".join(lines))


def generate_typescript_event_inventory(schemas: dict, output_dir: Path) -> None:
    """Emit the canonical event-type inventory for the TypeScript SDK.

    Mirrors the web SDK's generated ``KNOWN_AGENT_EVENT_TYPES`` so the
    TypeScript event parser (``sdks/typescript/src/events.ts``) can fail closed
    on a wire frame whose ``type`` is not in the schema authority instead of
    fabricating an ``UnknownEvent`` (dogma rows #283/#222).
    """
    output_dir.mkdir(parents=True, exist_ok=True)
    known_event_types = _known_event_types(schemas)
    known_items = ",\n  ".join(json.dumps(value) for value in known_event_types)
    lines = [
        "// Generated event-type inventory for the Meerkat TypeScript SDK",
        "// Source: artifacts/schemas/events.json (WireEvent.known_event_types)",
        "//",
        "// This is the single source of truth for the fail-closed event parser.",
        "// A wire frame whose `type` is not in this set is a contract violation",
        "// for a version-matched client and must be rejected, not coerced.",
        "",
        "export const KNOWN_AGENT_EVENT_TYPES = [",
        f"  {known_items}",
        "] as const;",
        "",
        "export type KnownAgentEventType = typeof KNOWN_AGENT_EVENT_TYPES[number];",
        "",
        "/** True iff `type` is a schema-known agent event discriminant. */",
        "export function isKnownAgentEventType(type: string): type is KnownAgentEventType {",
        "  return (KNOWN_AGENT_EVENT_TYPES as readonly string[]).includes(type);",
        "}",
        "",
    ]
    _write_generated(output_dir / "events.ts", "\n".join(lines))


def generate_python_event_inventory(schemas: dict, output_dir: Path) -> None:
    """Emit the canonical event-type inventory for the Python SDK.

    The frozenset drives the fail-closed parser in
    ``sdks/python/meerkat/events.py`` (dogma row #283 Python analog).
    """
    output_dir.mkdir(parents=True, exist_ok=True)
    known_event_types = _known_event_types(schemas)
    known_items = ",\n    ".join(json.dumps(value) for value in known_event_types)
    content = (
        '"""Generated canonical event-type inventory for the Meerkat Python SDK.\n\n'
        "Source: artifacts/schemas/events.json (WireEvent.known_event_types)\n\n"
        "Single source of truth for the fail-closed event parser: a wire frame\n"
        "whose ``type`` is not in this set is a contract violation for a\n"
        'version-matched client and must be rejected, not coerced.\n"""\n\n'
        "from __future__ import annotations\n\n"
        "KNOWN_AGENT_EVENT_TYPES: frozenset[str] = frozenset({\n"
        f"    {known_items},\n"
        "})\n\n\n"
        "def is_known_agent_event_type(event_type: str) -> bool:\n"
        '    """True iff ``event_type`` is a schema-known agent event discriminant."""\n'
        "    return event_type in KNOWN_AGENT_EVENT_TYPES\n"
    )
    _write_generated(output_dir / "event_inventory.py", content)


def _version_compat_doc() -> str:
    return (
        "Compatibility: same major version (for 1.0+), or same major+minor "
        "(for 0.x). Mirrors `meerkat_contracts::ContractVersion::is_compatible_with`."
    )


def generate_typescript_version_compat(schemas: dict, output_dir: Path) -> None:
    """Emit the version-compatibility helper for the TypeScript SDK.

    Mirrors ``ContractVersion::is_compatible_with`` so the SDK stops
    hand-implementing the compatibility rule (dogma row #193).
    """
    output_dir.mkdir(parents=True, exist_ok=True)
    lines = [
        "// Generated contract-version compatibility helper for the Meerkat SDK",
        "// Source: meerkat-contracts ContractVersion::is_compatible_with (version.rs)",
        "//",
        f"// {_version_compat_doc()}",
        "",
        "// ContractVersion::from_str strips the first '-' and its suffix, then parses three u32s.",
        "function coreParts(version: string): number[] | null {",
        '  if (typeof version !== "string") return null;',
        '  const fields = version.split("-", 1)[0].split(".");',
        r"  if (fields.length !== 3 || !fields.every((field) => /^\+?[0-9]+$/.test(field))) {",
        "    return null;",
        "  }",
        "  const parts = fields.map(Number);",
        "  return parts.every((part) => part <= 0xffffffff) ? parts : null;",
        "}",
        "",
        "/**",
        " * True iff a server contract version is compatible with a client contract",
        " * version under the canonical rule (0.x: same major+minor; >=1.0: same major).",
        " */",
        "export function isCompatibleWith(server: string, client: string): boolean {",
        "  const s = coreParts(server);",
        "  const c = coreParts(client);",
        "  if (s === null || c === null) {",
        "    return false;",
        "  }",
        "  if (s[0] === 0 && c[0] === 0) {",
        "    return s[1] === c[1];",
        "  }",
        "  return s[0] === c[0];",
        "}",
        "",
    ]
    _write_generated(output_dir / "version_compat.ts", "\n".join(lines))


def generate_python_version_compat(schemas: dict, output_dir: Path) -> None:
    """Emit the version-compatibility helper for the Python SDK (dogma row #193)."""
    output_dir.mkdir(parents=True, exist_ok=True)
    content = (
        '"""Generated contract-version compatibility helper for the Meerkat SDK.\n\n'
        "Source: meerkat-contracts ContractVersion::is_compatible_with (version.rs)\n\n"
        f"{_version_compat_doc()}\n"
        '"""\n\n'
        "from __future__ import annotations\n\n\n"
        "def _core_parts(version: str) -> list[int] | None:\n"
        "    # ContractVersion::from_str strips the first '-' and its suffix, then parses three u32s.\n"
        "    if not isinstance(version, str):\n"
        "        return None\n"
        '    fields = version.partition("-")[0].split(".")\n'
        "    if len(fields) != 3:\n"
        "        return None\n"
        "    parts = []\n"
        "    for field in fields:\n"
        '        digits = field.removeprefix("+")\n'
        "        if not digits.isascii() or not digits.isdecimal():\n"
        "            return None\n"
        '        digits = digits.lstrip("0") or "0"\n'
        "        if len(digits) > 10 or int(digits) > 0xFFFFFFFF:\n"
        "            return None\n"
        "        parts.append(int(digits))\n"
        "    return parts\n\n\n"
        "def is_compatible_with(server: str, client: str) -> bool:\n"
        '    """True iff a server contract version is compatible with a client version.\n\n'
        "    Canonical rule: 0.x requires same major+minor; >=1.0 requires same major.\n"
        '    """\n'
        "    s_parts = _core_parts(server)\n"
        "    c_parts = _core_parts(client)\n"
        "    if s_parts is None or c_parts is None:\n"
        "        return False\n"
        "    if s_parts[0] == 0 and c_parts[0] == 0:\n"
        "        return s_parts[1] == c_parts[1]\n"
        "    return s_parts[0] == c_parts[0]\n"
    )
    _write_generated(output_dir / "version_compat.py", content)


def _contract_string_list(source: dict[str, Any], key: str) -> list[str]:
    values = source.get(key)
    if not isinstance(values, list) or not all(isinstance(value, str) for value in values):
        raise KeyError(f"auth connection contract `{key}` must be a string array")
    return values


def _contract_string_map(
    source: dict[str, Any],
    key: str,
    required_keys: list[str],
) -> dict[str, list[str]]:
    values = source.get(key)
    if not isinstance(values, dict):
        raise KeyError(f"auth connection contract `{key}` must be a string array map")
    missing = [provider for provider in required_keys if provider not in values]
    extra = sorted(provider for provider in values if provider not in required_keys)
    if missing or extra:
        raise KeyError(
            f"auth connection contract `{key}` provider keys mismatch: "
            f"missing={missing}, extra={extra}"
        )
    result: dict[str, list[str]] = {}
    for provider in required_keys:
        provider_values = values[provider]
        if not isinstance(provider_values, list) or not all(
            isinstance(value, str) for value in provider_values
        ):
            raise KeyError(
                f"auth connection contract `{key}.{provider}` must be a string array"
            )
        result[provider] = provider_values
    return result


def _ts_const_array(name: str, values: list[str]) -> list[str]:
    rendered = ",\n  ".join(json.dumps(value) for value in values)
    return [
        f"export const {name} = [",
        f"  {rendered}",
        "] as const;",
        "",
    ]


def _ts_const_array_record(
    name: str,
    values: dict[str, list[str]],
    satisfies: str,
) -> list[str]:
    lines = [f"export const {name} = {{"]
    for key, entries in values.items():
        lines.append(f"  {key}: [")
        for entry in entries:
            lines.append(f"    {json.dumps(entry)},")
        lines.append("  ],")
    lines.append(f"}} as const satisfies {satisfies};")
    lines.append("")
    return lines


def _auth_rpc_method_key(method_name: str) -> str:
    parts = method_name.removeprefix("auth/").split("/")
    return parts[0] + "".join(_pascal_case(part) for part in parts[1:])


def _auth_rpc_methods(schemas: dict[str, Any]) -> dict[str, str]:
    expected = [
        "auth/profile/list",
        "auth/profile/get",
        "auth/profile/create",
        "auth/profile/delete",
        "auth/login/start",
        "auth/login/complete",
        "auth/login/cancel",
        "auth/login/device_start",
        "auth/login/device_complete",
        "auth/login/provision_api_key",
        "auth/status/get",
        "auth/logout",
    ]
    methods = schemas.get("rpc-methods", {}).get("methods", [])
    if not isinstance(methods, list):
        raise KeyError("rpc-methods.json must contain a methods array")
    available = {
        method.get("name")
        for method in methods
        if isinstance(method, dict) and isinstance(method.get("name"), str)
    }
    missing = [name for name in expected if name not in available]
    if missing:
        raise KeyError(f"rpc-methods.json is missing auth methods: {missing}")
    return {_auth_rpc_method_key(name): name for name in expected}


def generate_web_runtime_types(output_dir: Path) -> None:
    """Emit the @rkat/web runtime bootstrap contracts (K21).

    `RuntimeConfig` / `InitResult` / `SessionConfig` / `AuthBindingRef` are
    browser-runtime bootstrap shapes owned by this generator (the WASM
    runtime's `init_runtime*` exports produce/consume them); `runtime.ts`
    parses init output through the emitted fail-closed `parseInitResult`
    guard instead of a blind cast.
    """
    output_dir.mkdir(parents=True, exist_ok=True)
    content = """// Generated runtime bootstrap contracts for @rkat/web
// Source: tools/sdk-codegen/generate.py (generate_web_runtime_types)
import type { RuntimeProfileCapability } from './session.js';

/** Mobpack trust verification policy. 'strict' (the default) rejects
 * unsigned and unknown-signer packs; 'permissive' is an explicit host
 * opt-in, never the default. */
export type MobpackTrustPolicy = 'strict' | 'permissive';

/** Host-supplied mobpack trust configuration.
 *
 * The browser analogue of the native user/project trust stores: signer id ->
 * Ed25519 public key (64 hex chars). Omitted means strict policy + empty
 * store, so every pack ingress (`initFromMobpack`, `createSession`) fails
 * closed.
 */
export interface MobpackTrustConfig {
  /** Verification policy. Default: 'strict'. */
  policy?: MobpackTrustPolicy;
  /** Trusted signers: signer id -> Ed25519 public key hex. */
  trustedSigners?: Record<string, string>;
}

/** Configuration for runtime initialization. */
export interface RuntimeConfig {
  /** Anthropic API key. */
  anthropicApiKey?: string;
  /** OpenAI API key. */
  openaiApiKey?: string;
  /** Gemini API key. */
  geminiApiKey?: string;
  /** Default model for new sessions. */
  model?: string;
  /** Maximum concurrent sessions. Default: 100000 (matches the WASM runtime
   * `default_max_sessions` / `MAX_SESSIONS`). */
  maxSessions?: number;
  /** Anthropic base URL (e.g. for proxy deployments). */
  anthropicBaseUrl?: string;
  /** OpenAI base URL. */
  openaiBaseUrl?: string;
  /** Gemini base URL. */
  geminiBaseUrl?: string;
  /** Mobpack trust store + policy for this runtime. */
  mobpackTrust?: MobpackTrustConfig;
  /** Capabilities the host requires before installing this runtime. */
  requiredCapabilities?: RuntimeProfileCapability[];
}

/** Result from runtime initialization. */
export interface InitResult {
  status: 'initialized';
  /** Opaque browser instance handle used for exact teardown. */
  runtime_handle: string;
  model: string;
  providers: string[];
  max_sessions?: number;
}

/** Structural reference to a realm binding. */
export interface AuthBindingRef {
  realm: string;
  binding: string;
  profile?: string;
}

/** Configuration for creating a direct (non-mob) session.
 *
 * Per-session api_key / base_url fields are deleted. Credentials flow from
 * bootstrap-populated realm config (`initRuntimeFromConfig`) or the host's
 * registered external-auth resolver (`register_external_auth_resolver`).
 */
export interface SessionConfig {
  /** LLM model identifier. */
  model: string;
  /** Optional structural auth binding reference. */
  authBinding?: AuthBindingRef;
  /** System prompt. */
  systemPrompt?: string;
  /** Max tokens per response. Default: 4096. */
  maxTokens?: number;
  /** Enable comms for this session. */
  commsName?: string;
  /** Keep the session available for runtime-admitted work between turns. */
  keepAlive?: boolean;
  /** Capabilities required before this session is materialized. */
  requiredCapabilities?: RuntimeProfileCapability[];
  /** Application-defined labels. */
  labels?: Record<string, string>;
  /** Additional instruction sections appended to the system prompt. */
  additionalInstructions?: string[];
  /** Opaque application context. */
  appContext?: unknown;
  /**
   * The session's provider-neutral reasoning effort level. Meerkat checks it
   * against the model on the route that serves the request and writes the
   * provider's own field; a level the model or route does not accept is
   * refused before any provider request.
   */
  reasoningEffort?: 'none' | 'minimal' | 'low' | 'medium' | 'high' | 'xhigh' | 'max';
}

/** Fail-closed parse guard for WASM `init_runtime*` output (K19/K21).
 *
 * Throws on anything that is not the `InitResult` contract — malformed init
 * output must never be blind-cast into a success shape.
 */
export function parseInitResult(json: string): InitResult {
  let value: unknown;
  try {
    value = JSON.parse(json);
  } catch (err) {
    throw new Error(`invalid InitResult: not JSON: ${String(err)}`);
  }
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new Error(`invalid InitResult: expected object, got: ${json}`);
  }
  const record = value as Record<string, unknown>;
  if (record.status !== 'initialized') {
    throw new Error(`invalid InitResult: status must be 'initialized': ${json}`);
  }
  if (typeof record.runtime_handle !== 'string' || record.runtime_handle.length === 0) {
    throw new Error(`invalid InitResult: runtime_handle must be a nonempty string: ${json}`);
  }
  if (typeof record.model !== 'string') {
    throw new Error(`invalid InitResult: model must be a string: ${json}`);
  }
  if (
    !Array.isArray(record.providers) ||
    !record.providers.every((provider) => typeof provider === 'string')
  ) {
    throw new Error(`invalid InitResult: providers must be a string array: ${json}`);
  }
  if (record.max_sessions !== undefined && typeof record.max_sessions !== 'number') {
    throw new Error(`invalid InitResult: max_sessions must be a number: ${json}`);
  }
  return {
    status: 'initialized',
    runtime_handle: record.runtime_handle,
    model: record.model,
    providers: record.providers as string[],
    max_sessions: record.max_sessions as number | undefined,
  };
}
"""
    _write_generated(output_dir / "runtime.ts", content)


def generate_web_session_types(schemas: dict, output_dir: Path) -> None:
    """Emit direct-session types from the canonical run/read wire schemas."""
    output_dir.mkdir(parents=True, exist_ok=True)
    wire = schemas["wire-types"]
    definitions: dict[str, Any] = {}
    roots: dict[str, Any] = {}
    for name in ("WireRunResult", "WireSessionInfo", "InjectSystemContextResult", "RuntimeProfileRefusal", "WireTurnInputOptions", "WireRunStopReceipt", "WireQueuedInputRecall"):
        schema = _lookup_named_schema(wire, name)
        if not schema:
            raise KeyError(f"canonical {name} schema is missing")
        roots[name] = schema
        for dependency, definition in schema.get("$defs", {}).items():
            if dependency in definitions and definitions[dependency] != definition:
                raise ValueError(f"conflicting canonical session definition: {dependency}")
            definitions[dependency] = definition
    schema_root = dict(wire)
    schema_root["$defs"] = {**wire.get("$defs", {}), **definitions}
    lines = [
        "// Generated direct-session contracts for @rkat/web",
        "// Source: artifacts/schemas/wire-types.json",
        "// Regenerate with: python3 tools/sdk-codegen/generate.py",
        "",
    ]
    for name, schema in sorted({**definitions, **roots}.items()):
        lines.append(f"export type {name} = {_web_events_ts_type(schema_root, schema)};\n")
    lines.append("/** Canonical session/read projection. */")
    lines.append("export type SessionState = WireSessionInfo;\n")
    _write_generated(output_dir / "session.ts", "\n".join(lines))


def generate_web_auth_types(schemas: dict, output_dir: Path) -> None:
    output_dir.mkdir(parents=True, exist_ok=True)
    contracts = schemas.get("auth-connection-contracts", {})
    wire_schema = schemas.get("wire-types", {})
    params_schema = schemas.get("params", {})
    required_wire_types = [
        "WireAuthBindingRef",
        "WireBackendProfile",
        "WireAuthProfile",
        "WireProviderBinding",
        "WireRealmConnectionSet",
        "WireBindingIdentity",
        "WireAuthProfileCreated",
        "WireAuthProfileDetail",
        "WireAuthProfileCleared",
        "WireLoginStart",
        "WireLoginReady",
        "WireDeviceStart",
        "WireDeviceCompleteResult",
        "WireProvisionApiKeyResult",
        "WireRealmSummary",
        "WireRealmList",
        "WireAuthProfilesList",
        "WireAuthStatus",
        "WireAuthStatusDetail",
        "WireAuthError",
    ]
    required_param_types = [
        "RealmIdParams",
        "BindingIdParams",
        "CreateProfileParams",
        "LoginStartParams",
        "LoginCompleteParams",
        "DeviceStartParams",
        "DeviceCompleteParams",
        "ProvisionApiKeyParams",
    ]
    missing_wire = [name for name in required_wire_types if not _lookup_named_schema(wire_schema, name)]
    missing_params = [name for name in required_param_types if not _lookup_named_schema(params_schema, name)]
    if missing_wire or missing_params:
        raise KeyError(
            "missing auth connection schemas for web codegen: "
            f"wire={missing_wire}, params={missing_params}"
        )
    providers = _contract_string_list(contracts, "providers")
    oauth_providers = _contract_string_list(contracts, "oauth_providers")
    backend_kinds = _contract_string_list(contracts, "backend_kinds")
    auth_methods = _contract_string_list(contracts, "auth_methods")
    provider_backend_kinds = _contract_string_map(
        contracts,
        "provider_backend_kinds",
        providers,
    )
    provider_auth_methods = _contract_string_map(
        contracts,
        "provider_auth_methods",
        providers,
    )
    source_kinds = _contract_string_list(contracts, "credential_source_kinds")
    status_states = _contract_string_list(contracts, "auth_status_states")
    device_states = _contract_string_list(contracts, "device_complete_states")
    ready_state = contracts.get("login_ready_state")
    if not isinstance(ready_state, str):
        raise KeyError("auth connection contract `login_ready_state` must be a string")
    rpc_methods = _auth_rpc_methods(schemas)

    lines: list[str] = [
        "// Generated auth/connection wire contracts for @rkat/web",
        "// Sources: artifacts/schemas/rpc-methods.json, wire-types.json, auth-connection-contracts.json",
        "",
    ]

    lines.extend(_ts_const_array("WIRE_AUTH_PROVIDERS", providers))
    lines.append("export type WireAuthProvider = typeof WIRE_AUTH_PROVIDERS[number];")
    lines.append("")
    lines.extend(_ts_const_array("WIRE_OAUTH_PROVIDERS", oauth_providers))
    lines.append("export type WireOAuthProvider = typeof WIRE_OAUTH_PROVIDERS[number];")
    lines.append("")
    lines.extend(_ts_const_array("WIRE_BACKEND_KINDS", backend_kinds))
    lines.append("export type WireBackendKind = typeof WIRE_BACKEND_KINDS[number];")
    lines.append("")
    lines.extend(_ts_const_array("WIRE_AUTH_METHODS", auth_methods))
    lines.append("export type WireAuthMethod = typeof WIRE_AUTH_METHODS[number];")
    lines.append("")
    lines.extend(
        _ts_const_array_record(
            "WIRE_PROVIDER_BACKEND_KINDS",
            provider_backend_kinds,
            "Record<WireAuthProvider, readonly WireBackendKind[]>",
        )
    )
    lines.extend(
        _ts_const_array_record(
            "WIRE_PROVIDER_AUTH_METHODS",
            provider_auth_methods,
            "Record<WireAuthProvider, readonly WireAuthMethod[]>",
        )
    )
    lines.extend(_ts_const_array("WIRE_CREDENTIAL_SOURCE_KINDS", source_kinds))
    lines.append(
        "export type WireCredentialSourceKind = typeof WIRE_CREDENTIAL_SOURCE_KINDS[number];"
    )
    lines.append("")
    lines.extend(_ts_const_array("WIRE_AUTH_STATUS_STATES", status_states))
    lines.append("export type WireAuthStatusState = typeof WIRE_AUTH_STATUS_STATES[number];")
    lines.append("")
    lines.extend(_ts_const_array("WIRE_DEVICE_COMPLETE_STATES", device_states))
    lines.append(
        "export type WireDeviceCompleteState = typeof WIRE_DEVICE_COMPLETE_STATES[number];"
    )
    lines.append("")
    lines.append(f"export const WIRE_LOGIN_READY_STATE = {json.dumps(ready_state)} as const;")
    lines.append("")

    lines.append("export const AUTH_RPC_METHODS = {")
    for key, method in rpc_methods.items():
        lines.append(f"  {key}: {json.dumps(method)},")
    lines.append("} as const;")
    lines.append("")
    lines.append("export type AuthRpcMethod = typeof AUTH_RPC_METHODS[keyof typeof AUTH_RPC_METHODS];")
    lines.append("")

    lines.extend(
        [
            "export interface WireAuthBindingRef {",
            "  realm: string;",
            "  binding: string;",
            "  profile?: string | null;",
            "}",
            "",
            "export interface RealmIdParams {",
            "  realm_id: string;",
            "}",
            "",
            "export interface BindingIdParams {",
            "  realm_id: string;",
            "  binding_id: string;",
            "  profile_id?: string | null;",
            "}",
            "",
            "export interface CreateProfileParams extends BindingIdParams {",
            "  auth_method: WireAuthMethod;",
            "  secret: string;",
            "}",
            "",
            "/** Configured account binding of an MCP server that names no account. */",
            "export type WireMcpAccountSelection = 'discover' | 'unverified';",
            "",
            "/** Whether an MCP credential proves an account; `unverified` never has `account_id`. */",
            "export type WireMcpAccountVerification = 'verified' | 'unverified' | 'legacy';",
            "",
            "/** MCP server addressed by auth/login/* and auth/status/get. */",
            "export interface WireMcpAuthTarget {",
            "  server_name: string;",
            "  server_url: string;",
            "  oauth_account?: string | null;",
            "  oauth_account_selection?: WireMcpAccountSelection | null;",
            "}",
            "",
            "export interface ProviderLoginStartParams extends BindingIdParams {",
            "  provider: WireOAuthProvider;",
            "  redirect_uri: string;",
            "}",
            "",
            "export interface McpLoginStartParams {",
            "  mcp: WireMcpAuthTarget;",
            "  redirect_uri: string;",
            "}",
            "",
            "export type LoginStartParams = ProviderLoginStartParams | McpLoginStartParams;",
            "",
            "export interface ProviderLoginCompleteParams extends BindingIdParams {",
            "  provider: WireOAuthProvider;",
            "  code: string;",
            "  state: string;",
            "  redirect_uri: string;",
            "}",
            "",
            "export interface McpLoginCompleteParams {",
            "  mcp: WireMcpAuthTarget;",
            "  code: string;",
            "  state: string;",
            "  redirect_uri: string;",
            "}",
            "",
            "export type LoginCompleteParams = ProviderLoginCompleteParams | McpLoginCompleteParams;",
            "",
            "export interface McpLoginCancelParams {",
            "  mcp: WireMcpAuthTarget;",
            "  state: string;",
            "}",
            "",
            "/** Cancel by the non-secret `attempt.ref` that auth/status/get reports. */",
            "export interface McpLoginCancelAttemptParams {",
            "  mcp: WireMcpAuthTarget;",
            "  attempt_ref: string;",
            "}",
            "",
            "export type LoginCancelParams = McpLoginCancelParams | McpLoginCancelAttemptParams;",
            "",
            "export interface DeviceStartParams extends BindingIdParams {",
            "  provider: WireOAuthProvider;",
            "}",
            "",
            "export interface DeviceCompleteParams extends BindingIdParams {",
            "  provider: WireOAuthProvider;",
            "  device_code: string;",
            "}",
            "",
            "export interface ProvisionApiKeyParams {",
            "  access_token: string;",
            "  realm_id?: string | null;",
            "  binding_id?: string | null;",
            "  profile_id?: string | null;",
            "}",
            "",
            "export interface WireBackendProfile {",
            "  id: string;",
            "  provider: WireAuthProvider;",
            "  backend_kind: WireBackendKind;",
            "  base_url?: string | null;",
            "  options?: unknown;",
            "  /** OpenAI backends: whether Meerkat's OpenAI prompt-cache fields apply here. Omitted for other providers. */",
            "  prompt_cache_applicable?: boolean | null;",
            "}",
            "",
            "export interface WireAuthProfile {",
            "  id: string;",
            "  provider: WireAuthProvider;",
            "  auth_method: WireAuthMethod;",
            "  source_kind: WireCredentialSourceKind;",
            "}",
            "",
            "export interface WireProviderBinding {",
            "  id: string;",
            "  backend_profile: string;",
            "  auth_profile: string;",
            "  credential_account?: string | null;",
            "  default_model?: string | null;",
            "  allow_auth_override?: boolean;",
            "  require_metadata_account?: boolean;",
            "  require_metadata_workspace?: boolean;",
            "}",
            "",
            "export interface WireRealmConnectionSet {",
            "  realm_id: string;",
            "  backends: Record<string, WireBackendProfile>;",
            "  auth_profiles: Record<string, WireAuthProfile>;",
            "  bindings: Record<string, WireProviderBinding>;",
            "  default_binding?: string | null;",
            "}",
            "",
            "export interface WireBindingIdentity {",
            "  realm_id: string;",
            "  binding_id: string;",
            "  auth_binding: WireAuthBindingRef;",
            "}",
            "",
            "export interface WireAuthProfileCreated extends WireBindingIdentity {",
            "  profile_id: string;",
            "  provider: WireAuthProvider;",
            "  auth_method: WireAuthMethod;",
            "  stored: boolean;",
            "}",
            "",
            "export interface WireAuthProfileDetail {",
            "  auth_binding: WireAuthBindingRef;",
            "  binding_id: string;",
            "  profile_id: string;",
            "  auth_profile: WireAuthProfile;",
            "}",
            "",
            "export interface WireAuthProfileCleared extends WireBindingIdentity {",
            "  profile_id: string;",
            "  cleared: boolean;",
            "}",
            "",
            "export interface WireProviderLoginStart {",
            "  authorize_url: string;",
            "  state: string;",
            "  redirect_uri: string;",
            "  provider: WireOAuthProvider;",
            "}",
            "",
            "/** Host-channel data: never pass to an agent, tool result, transcript or log. */",
            "export interface WireMcpLoginStart {",
            "  authorize_url: string;",
            "  state: string;",
            "  redirect_uri: string;",
            "  mcp: WireMcpAuthTarget;",
            "  disposition: 'started' | 'joined';",
            "}",
            "",
            "export type WireLoginStart = WireProviderLoginStart | WireMcpLoginStart;",
            "",
            "export interface WireProviderLoginReady extends WireBindingIdentity {",
            "  state?: typeof WIRE_LOGIN_READY_STATE | null;",
            "  profile_id: string;",
            "  provider: WireOAuthProvider;",
            "  expires_at?: string | null;",
            "  has_refresh_token: boolean;",
            "  scopes: string[];",
            "}",
            "",
            "export interface WireMcpLoginReady {",
            "  mcp: WireMcpAuthTarget;",
            "  account_id?: string | null;",
            "  account_verification: WireMcpAccountVerification;",
            "  expires_at?: string | null;",
            "  has_refresh_token: boolean;",
            "  scopes: string[];",
            "}",
            "",
            "export type WireLoginReady = WireProviderLoginReady | WireMcpLoginReady;",
            "",
            "export interface WireLoginCancelled {",
            "  mcp: WireMcpAuthTarget;",
            "  cancelled: boolean;",
            "}",
            "",
            "export type WireMcpAuthPhase = 'authorized' | 'reauth_required' | 'authorization_required';",
            "",
            "export type WireMcpAuthAttemptPhase = 'pending';",
            "",
            "/** A pending login attempt: a non-secret reference and its expiry, never the authorize URL or state. */",
            "export interface WireMcpAuthAttempt {",
            "  ref: string;",
            "  phase: WireMcpAuthAttemptPhase;",
            "  expires_at: string;",
            "}",
            "",
            "export interface WireMcpAuthStatus {",
            "  mcp: WireMcpAuthTarget;",
            "  phase: WireMcpAuthPhase;",
            "  account_verification: WireMcpAccountVerification;",
            "  expires_at?: string | null;",
            "  account_id?: string | null;",
            "  attempt?: WireMcpAuthAttempt | null;",
            "}",
            "",
            "export interface WireMcpLoggedOut {",
            "  mcp: WireMcpAuthTarget;",
            "  cleared: boolean;",
            "}",
            "",
            "/** auth/logout params: a provider binding or an MCP server target. */",
            "export type AuthLogoutParams = BindingIdParams | { mcp: WireMcpAuthTarget };",
            "",
            "export type WireAuthLogoutResult = WireAuthProfileCleared | WireMcpLoggedOut;",
            "",
            "export interface WireDeviceStart {",
            "  device_code: string;",
            "  user_code: string;",
            "  verification_uri: string;",
            "  verification_uri_complete?: string | null;",
            "  expires_in: number;",
            "  interval: number;",
            "  provider: WireOAuthProvider;",
            "}",
            "",
            "export type WireDeviceCompletePending = { state: \"pending\" };",
            "export type WireDeviceCompleteSlowDown = { state: \"slow_down\" };",
            "export type WireDeviceCompleteAccessDenied = { state: \"access_denied\" };",
            "export type WireDeviceCompleteExpired = { state: \"expired\" };",
            "export type WireDeviceCompleteReady = WireProviderLoginReady & { state: typeof WIRE_LOGIN_READY_STATE };",
            "export type WireDeviceCompleteResult =",
            "  | WireDeviceCompletePending",
            "  | WireDeviceCompleteSlowDown",
            "  | WireDeviceCompleteAccessDenied",
            "  | WireDeviceCompleteExpired",
            "  | WireDeviceCompleteReady;",
            "",
            "export interface WireProvisionApiKeyResult extends WireBindingIdentity {",
            "  profile_id: string;",
            "  provider: WireAuthProvider;",
            "  auth_mode: WireAuthMethod;",
            "  has_api_key: boolean;",
            "  scopes: string[];",
            "}",
            "",
            "export interface WireRealmSummary {",
            "  realm_id: string;",
            "  default_binding?: string | null;",
            "  backend_count: number;",
            "  auth_profile_count: number;",
            "  binding_count: number;",
            "}",
            "",
            "export interface WireRealmList {",
            "  realms: WireRealmSummary[];",
            "}",
            "",
            "export interface WireAuthProfilesList {",
            "  realm_id: string;",
            "  auth_profiles: WireAuthProfile[];",
            "  backend_profiles: WireBackendProfile[];",
            "  bindings: WireProviderBinding[];",
            "}",
            "",
            "export interface WireAuthError {",
            "  kind: string;",
            "  [key: string]: unknown;",
            "}",
            "",
            "export interface WireAuthStatus {",
            "  profile_id: string;",
            "  provider: WireAuthProvider;",
            "  auth_method: WireAuthMethod;",
            "  state: WireAuthStatusState;",
            "  expires_at?: string | null;",
            "  last_refresh_at?: string | null;",
            "  account_id?: string | null;",
            "  last_error?: WireAuthError | null;",
            "}",
            "",
            "/** What a non-blocking status read could not observe about a stored credential. */",
            "export type WireCredentialObservation =",
            "  | 'not_observed'",
            "  | 'owner_busy'",
            "  | 'pending'",
            "  | 'denied'",
            "  | 'interaction_required'",
            "  | 'unavailable';",
            "",
            "export interface WireAuthStatusDetail extends WireBindingIdentity {",
            "  profile_id: string;",
            "  provider: WireAuthProvider;",
            "  auth_method: WireAuthMethod;",
            "  state: WireAuthStatusState;",
            "  expires_at?: string | null;",
            "  last_refresh_at?: string | null;",
            "  account_id?: string | null;",
            "  has_refresh_token: boolean;",
            "  /** Set when the credential store did not answer this status read; never absence. */",
            "  credential_observation?: WireCredentialObservation | null;",
            "}",
            "",
            "export class WebAuthContractError extends TypeError {",
            "  constructor(message: string) {",
            "    super(message);",
            "    this.name = 'WebAuthContractError';",
            "  }",
            "}",
            "",
            "function fail(path: string, expected: string): never {",
            "  throw new WebAuthContractError(`${path}: expected ${expected}`);",
            "}",
            "",
            "function hasOwn(record: Record<string, unknown>, key: string): boolean {",
            "  return Object.prototype.hasOwnProperty.call(record, key);",
            "}",
            "",
            "function expectRecord(value: unknown, path: string): Record<string, unknown> {",
            "  if (value === null || typeof value !== 'object' || Array.isArray(value)) {",
            "    fail(path, 'object');",
            "  }",
            "  return value as Record<string, unknown>;",
            "}",
            "",
            "function expectString(value: unknown, path: string): string {",
            "  if (typeof value !== 'string') fail(path, 'string');",
            "  return value;",
            "}",
            "",
            "function expectBoolean(value: unknown, path: string): boolean {",
            "  if (typeof value !== 'boolean') fail(path, 'boolean');",
            "  return value;",
            "}",
            "",
            "function expectNumber(value: unknown, path: string): number {",
            "  if (typeof value !== 'number' || !Number.isFinite(value)) fail(path, 'finite number');",
            "  return value;",
            "}",
            "",
            "function optionalString(record: Record<string, unknown>, key: string, path: string): void {",
            "  if (hasOwn(record, key) && record[key] !== null && record[key] !== undefined) {",
            "    expectString(record[key], path);",
            "  }",
            "}",
            "",
            "function optionalBoolean(record: Record<string, unknown>, key: string, path: string): void {",
            "  if (hasOwn(record, key) && record[key] !== null && record[key] !== undefined) {",
            "    expectBoolean(record[key], path);",
            "  }",
            "}",
            "",
            "function expectStringArray(value: unknown, path: string): string[] {",
            "  if (!Array.isArray(value)) fail(path, 'string array');",
            "  value.forEach((item, index) => expectString(item, `${path}[${index}]`));",
            "  return value as string[];",
            "}",
            "",
            "function parseLiteral<T extends string>(",
            "  value: unknown,",
            "  allowed: readonly T[],",
            "  path: string,",
            "  label: string,",
            "): T {",
            "  if (typeof value !== 'string' || !(allowed as readonly string[]).includes(value)) {",
            "    fail(path, `${label} (${(allowed as readonly string[]).join(', ')})`);",
            "  }",
            "  return value as T;",
            "}",
            "",
            "function expectRecordMap<T>(",
            "  value: unknown,",
            "  path: string,",
            "  parse: (entry: unknown, entryPath: string) => T,",
            "): Record<string, T> {",
            "  const record = expectRecord(value, path);",
            "  const parsed: Record<string, T> = {};",
            "  for (const [key, entry] of Object.entries(record)) {",
            "    parsed[key] = parse(entry, `${path}.${key}`);",
            "  }",
            "  return parsed;",
            "}",
            "",
            "export function parseWireAuthProvider(value: unknown, path = 'provider'): WireAuthProvider {",
            "  return parseLiteral(value, WIRE_AUTH_PROVIDERS, path, 'wire auth provider');",
            "}",
            "",
            "export function parseWireOAuthProvider(value: unknown, path = 'provider'): WireOAuthProvider {",
            "  return parseLiteral(value, WIRE_OAUTH_PROVIDERS, path, 'wire OAuth provider');",
            "}",
            "",
            "export function parseWireBackendKind(value: unknown, path = 'backend_kind'): WireBackendKind {",
            "  return parseLiteral(value, WIRE_BACKEND_KINDS, path, 'wire backend kind');",
            "}",
            "",
            "export function parseWireAuthMethod(value: unknown, path = 'auth_method'): WireAuthMethod {",
            "  return parseLiteral(value, WIRE_AUTH_METHODS, path, 'wire auth method');",
            "}",
            "",
            "function validateProviderBackendKind(",
            "  provider: WireAuthProvider,",
            "  backendKind: WireBackendKind,",
            "  path: string,",
            "): void {",
            "  const allowed = WIRE_PROVIDER_BACKEND_KINDS[provider];",
            "  if (!(allowed as readonly string[]).includes(backendKind)) {",
            "    fail(path, `wire backend kind for provider ${provider} (${allowed.join(', ')})`);",
            "  }",
            "}",
            "",
            "function validateProviderAuthMethod(",
            "  provider: WireAuthProvider,",
            "  authMethod: WireAuthMethod,",
            "  path: string,",
            "): void {",
            "  const allowed = WIRE_PROVIDER_AUTH_METHODS[provider];",
            "  if (!(allowed as readonly string[]).includes(authMethod)) {",
            "    fail(path, `wire auth method for provider ${provider} (${allowed.join(', ')})`);",
            "  }",
            "}",
            "",
            "export function parseWireCredentialSourceKind(",
            "  value: unknown,",
            "  path = 'source_kind',",
            "): WireCredentialSourceKind {",
            "  return parseLiteral(value, WIRE_CREDENTIAL_SOURCE_KINDS, path, 'wire credential source kind');",
            "}",
            "",
            "export function parseWireAuthStatusState(value: unknown, path = 'state'): WireAuthStatusState {",
            "  return parseLiteral(value, WIRE_AUTH_STATUS_STATES, path, 'wire auth status state');",
            "}",
            "",
            "export function parseWireAuthBindingRef(value: unknown, path = 'auth_binding'): WireAuthBindingRef {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.realm, `${path}.realm`);",
            "  expectString(record.binding, `${path}.binding`);",
            "  optionalString(record, 'profile', `${path}.profile`);",
            "  return value as WireAuthBindingRef;",
            "}",
            "",
            "function validateBindingIdentity(record: Record<string, unknown>, path: string): void {",
            "  const realmId = expectString(record.realm_id, `${path}.realm_id`);",
            "  const bindingId = expectString(record.binding_id, `${path}.binding_id`);",
            "  const authBinding = parseWireAuthBindingRef(record.auth_binding, `${path}.auth_binding`);",
            "  if (authBinding.realm !== realmId) fail(`${path}.auth_binding.realm`, `same value as ${path}.realm_id`);",
            "  if (authBinding.binding !== bindingId) fail(`${path}.auth_binding.binding`, `same value as ${path}.binding_id`);",
            "}",
            "",
            "export function parseWireBackendProfile(value: unknown, path = 'backend_profile'): WireBackendProfile {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.id, `${path}.id`);",
            "  const provider = parseWireAuthProvider(record.provider, `${path}.provider`);",
            "  const backendKind = parseWireBackendKind(record.backend_kind, `${path}.backend_kind`);",
            "  validateProviderBackendKind(provider, backendKind, `${path}.backend_kind`);",
            "  optionalString(record, 'base_url', `${path}.base_url`);",
            "  optionalBoolean(record, 'prompt_cache_applicable', `${path}.prompt_cache_applicable`);",
            "  return value as WireBackendProfile;",
            "}",
            "",
            "export function parseWireAuthProfile(value: unknown, path = 'auth_profile'): WireAuthProfile {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.id, `${path}.id`);",
            "  const provider = parseWireAuthProvider(record.provider, `${path}.provider`);",
            "  const authMethod = parseWireAuthMethod(record.auth_method, `${path}.auth_method`);",
            "  validateProviderAuthMethod(provider, authMethod, `${path}.auth_method`);",
            "  parseWireCredentialSourceKind(record.source_kind, `${path}.source_kind`);",
            "  return value as WireAuthProfile;",
            "}",
            "",
            "export function parseWireProviderBinding(value: unknown, path = 'binding'): WireProviderBinding {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.id, `${path}.id`);",
            "  expectString(record.backend_profile, `${path}.backend_profile`);",
            "  expectString(record.auth_profile, `${path}.auth_profile`);",
            "  optionalString(record, 'credential_account', `${path}.credential_account`);",
            "  optionalString(record, 'default_model', `${path}.default_model`);",
            "  optionalBoolean(record, 'allow_auth_override', `${path}.allow_auth_override`);",
            "  optionalBoolean(record, 'require_metadata_account', `${path}.require_metadata_account`);",
            "  optionalBoolean(record, 'require_metadata_workspace', `${path}.require_metadata_workspace`);",
            "  return value as WireProviderBinding;",
            "}",
            "",
            "function indexWireProfiles<T extends { id: string }>(",
            "  profiles: readonly T[],",
            "  path: string,",
            "  label: string,",
            "): Record<string, T> {",
            "  const index: Record<string, T> = {};",
            "  profiles.forEach((profile, entryIndex) => {",
            "    if (hasOwn(index, profile.id)) fail(`${path}[${entryIndex}].id`, `unique ${label} id`);",
            "    index[profile.id] = profile;",
            "  });",
            "  return index;",
            "}",
            "",
            "function validateWireProviderBindings(",
            "  bindings: readonly (readonly [WireProviderBinding, string])[],",
            "  backends: Record<string, WireBackendProfile>,",
            "  authProfiles: Record<string, WireAuthProfile>,",
            "): void {",
            "  bindings.forEach(([binding, bindingPath]) => {",
            "    const backend = backends[binding.backend_profile];",
            "    if (backend === undefined) fail(`${bindingPath}.backend_profile`, 'known backend profile id');",
            "    const authProfile = authProfiles[binding.auth_profile];",
            "    if (authProfile === undefined) fail(`${bindingPath}.auth_profile`, 'known auth profile id');",
            "    if (backend.provider !== authProfile.provider) {",
            "      fail(",
            "        `${bindingPath}.auth_profile`,",
            "        `auth profile with provider ${backend.provider} for backend ${binding.backend_profile}`,",
            "      );",
            "    }",
            "  });",
            "}",
            "",
            "export function parseWireRealmConnectionSet(",
            "  value: unknown,",
            "  path = 'realm_connection_set',",
            "): WireRealmConnectionSet {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.realm_id, `${path}.realm_id`);",
            "  const backends = expectRecordMap(record.backends, `${path}.backends`, parseWireBackendProfile);",
            "  const authProfiles = expectRecordMap(record.auth_profiles, `${path}.auth_profiles`, parseWireAuthProfile);",
            "  const bindings = expectRecordMap(record.bindings, `${path}.bindings`, parseWireProviderBinding);",
            "  validateWireProviderBindings(",
            "    Object.entries(bindings).map(([key, binding]) => [binding, `${path}.bindings.${key}`] as const),",
            "    backends,",
            "    authProfiles,",
            "  );",
            "  optionalString(record, 'default_binding', `${path}.default_binding`);",
            "  return value as WireRealmConnectionSet;",
            "}",
            "",
            "export function parseWireAuthProfileCreated(",
            "  value: unknown,",
            "  path = 'auth_profile_created',",
            "): WireAuthProfileCreated {",
            "  const record = expectRecord(value, path);",
            "  validateBindingIdentity(record, path);",
            "  expectString(record.profile_id, `${path}.profile_id`);",
            "  const provider = parseWireAuthProvider(record.provider, `${path}.provider`);",
            "  const authMethod = parseWireAuthMethod(record.auth_method, `${path}.auth_method`);",
            "  validateProviderAuthMethod(provider, authMethod, `${path}.auth_method`);",
            "  expectBoolean(record.stored, `${path}.stored`);",
            "  return value as WireAuthProfileCreated;",
            "}",
            "",
            "export function parseWireAuthProfileDetail(",
            "  value: unknown,",
            "  path = 'auth_profile_detail',",
            "): WireAuthProfileDetail {",
            "  const record = expectRecord(value, path);",
            "  const bindingId = expectString(record.binding_id, `${path}.binding_id`);",
            "  const authBinding = parseWireAuthBindingRef(record.auth_binding, `${path}.auth_binding`);",
            "  if (authBinding.binding !== bindingId) fail(`${path}.auth_binding.binding`, `same value as ${path}.binding_id`);",
            "  expectString(record.profile_id, `${path}.profile_id`);",
            "  parseWireAuthProfile(record.auth_profile, `${path}.auth_profile`);",
            "  return value as WireAuthProfileDetail;",
            "}",
            "",
            "export function parseWireAuthProfileCleared(",
            "  value: unknown,",
            "  path = 'auth_profile_cleared',",
            "): WireAuthProfileCleared {",
            "  const record = expectRecord(value, path);",
            "  validateBindingIdentity(record, path);",
            "  expectString(record.profile_id, `${path}.profile_id`);",
            "  expectBoolean(record.cleared, `${path}.cleared`);",
            "  return value as WireAuthProfileCleared;",
            "}",
            "",
            "export function parseWireMcpAccountVerification(",
            "  value: unknown,",
            "  path = 'account_verification',",
            "): WireMcpAccountVerification {",
            "  parseLiteral(value, ['verified', 'unverified', 'legacy'], path, 'MCP account verification');",
            "  return value as WireMcpAccountVerification;",
            "}",
            "",
            "export function parseWireMcpAuthTarget(value: unknown, path = 'mcp'): WireMcpAuthTarget {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.server_name, `${path}.server_name`);",
            "  expectString(record.server_url, `${path}.server_url`);",
            "  optionalString(record, 'oauth_account', `${path}.oauth_account`);",
            "  if (",
            "    hasOwn(record, 'oauth_account_selection') &&",
            "    record.oauth_account_selection !== null &&",
            "    record.oauth_account_selection !== undefined",
            "  ) {",
            "    parseLiteral(",
            "      record.oauth_account_selection,",
            "      ['discover', 'unverified'],",
            "      `${path}.oauth_account_selection`,",
            "      'MCP account selection',",
            "    );",
            "  }",
            "  return value as WireMcpAuthTarget;",
            "}",
            "",
            "export function parseWireLoginStart(value: unknown, path = 'login_start'): WireLoginStart {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.authorize_url, `${path}.authorize_url`);",
            "  expectString(record.state, `${path}.state`);",
            "  expectString(record.redirect_uri, `${path}.redirect_uri`);",
            "  if (hasOwn(record, 'mcp')) {",
            "    parseWireMcpAuthTarget(record.mcp, `${path}.mcp`);",
            "    parseLiteral(record.disposition, ['started', 'joined'], `${path}.disposition`, 'MCP login disposition');",
            "    return value as WireMcpLoginStart;",
            "  }",
            "  parseWireOAuthProvider(record.provider, `${path}.provider`);",
            "  return value as WireProviderLoginStart;",
            "}",
            "",
            "export function parseWireProviderLoginReady(",
            "  value: unknown,",
            "  path = 'login_ready',",
            "): WireProviderLoginReady {",
            "  const record = expectRecord(value, path);",
            "  if (hasOwn(record, 'state') && record.state !== null && record.state !== undefined) {",
            "    parseLiteral(record.state, [WIRE_LOGIN_READY_STATE], `${path}.state`, 'wire login ready state');",
            "  }",
            "  validateBindingIdentity(record, path);",
            "  expectString(record.profile_id, `${path}.profile_id`);",
            "  parseWireOAuthProvider(record.provider, `${path}.provider`);",
            "  optionalString(record, 'expires_at', `${path}.expires_at`);",
            "  expectBoolean(record.has_refresh_token, `${path}.has_refresh_token`);",
            "  expectStringArray(record.scopes, `${path}.scopes`);",
            "  return value as WireProviderLoginReady;",
            "}",
            "",
            "export function parseWireLoginReady(value: unknown, path = 'login_ready'): WireLoginReady {",
            "  const record = expectRecord(value, path);",
            "  if (!hasOwn(record, 'mcp')) {",
            "    return parseWireProviderLoginReady(value, path);",
            "  }",
            "  parseWireMcpAuthTarget(record.mcp, `${path}.mcp`);",
            "  optionalString(record, 'account_id', `${path}.account_id`);",
            "  parseWireMcpAccountVerification(record.account_verification, `${path}.account_verification`);",
            "  optionalString(record, 'expires_at', `${path}.expires_at`);",
            "  expectBoolean(record.has_refresh_token, `${path}.has_refresh_token`);",
            "  expectStringArray(record.scopes, `${path}.scopes`);",
            "  return value as WireMcpLoginReady;",
            "}",
            "",
            "export function parseLoginCancelParams(params: LoginCancelParams): LoginCancelParams {",
            "  const record = expectRecord(params, 'login_cancel.params');",
            "  parseWireMcpAuthTarget(record.mcp, 'login_cancel.params.mcp');",
            "  if (hasOwn(record, 'attempt_ref')) {",
            "    if (hasOwn(record, 'state')) {",
            "      fail('login_cancel.params', 'either state or attempt_ref, not both');",
            "    }",
            "    expectString(record.attempt_ref, 'login_cancel.params.attempt_ref');",
            "    return params;",
            "  }",
            "  expectString(record.state, 'login_cancel.params.state');",
            "  return params;",
            "}",
            "",
            "export function parseWireLoginCancelled(value: unknown, path = 'login_cancelled'): WireLoginCancelled {",
            "  const record = expectRecord(value, path);",
            "  parseWireMcpAuthTarget(record.mcp, `${path}.mcp`);",
            "  expectBoolean(record.cancelled, `${path}.cancelled`);",
            "  return value as WireLoginCancelled;",
            "}",
            "",
            "export function parseWireMcpAuthAttempt(value: unknown, path = 'mcp_auth_attempt'): WireMcpAuthAttempt {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.ref, `${path}.ref`);",
            "  parseLiteral(record.phase, ['pending'], `${path}.phase`, 'MCP auth attempt phase');",
            "  expectString(record.expires_at, `${path}.expires_at`);",
            "  return value as WireMcpAuthAttempt;",
            "}",
            "",
            "export function parseWireMcpAuthStatus(value: unknown, path = 'mcp_auth_status'): WireMcpAuthStatus {",
            "  const record = expectRecord(value, path);",
            "  parseWireMcpAuthTarget(record.mcp, `${path}.mcp`);",
            "  parseLiteral(",
            "    record.phase,",
            "    ['authorized', 'reauth_required', 'authorization_required'],",
            "    `${path}.phase`,",
            "    'MCP auth phase',",
            "  );",
            "  parseWireMcpAccountVerification(record.account_verification, `${path}.account_verification`);",
            "  optionalString(record, 'expires_at', `${path}.expires_at`);",
            "  optionalString(record, 'account_id', `${path}.account_id`);",
            "  if (hasOwn(record, 'attempt') && record.attempt !== null && record.attempt !== undefined) {",
            "    parseWireMcpAuthAttempt(record.attempt, `${path}.attempt`);",
            "  }",
            "  return value as WireMcpAuthStatus;",
            "}",
            "",
            "export function parseWireMcpLoggedOut(value: unknown, path = 'mcp_logged_out'): WireMcpLoggedOut {",
            "  const record = expectRecord(value, path);",
            "  parseWireMcpAuthTarget(record.mcp, `${path}.mcp`);",
            "  expectBoolean(record.cleared, `${path}.cleared`);",
            "  return value as WireMcpLoggedOut;",
            "}",
            "",
            "export function parseWireDeviceStart(value: unknown, path = 'device_start'): WireDeviceStart {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.device_code, `${path}.device_code`);",
            "  expectString(record.user_code, `${path}.user_code`);",
            "  expectString(record.verification_uri, `${path}.verification_uri`);",
            "  optionalString(record, 'verification_uri_complete', `${path}.verification_uri_complete`);",
            "  expectNumber(record.expires_in, `${path}.expires_in`);",
            "  expectNumber(record.interval, `${path}.interval`);",
            "  parseWireOAuthProvider(record.provider, `${path}.provider`);",
            "  return value as WireDeviceStart;",
            "}",
            "",
            "export function parseWireDeviceCompleteResult(",
            "  value: unknown,",
            "  path = 'device_complete',",
            "): WireDeviceCompleteResult {",
            "  const record = expectRecord(value, path);",
            "  const state = parseLiteral(record.state, WIRE_DEVICE_COMPLETE_STATES, `${path}.state`, 'wire device complete state');",
            "  if (state === WIRE_LOGIN_READY_STATE) {",
            "    parseWireProviderLoginReady(value, path);",
            "  }",
            "  return value as WireDeviceCompleteResult;",
            "}",
            "",
            "export function parseWireProvisionApiKeyResult(",
            "  value: unknown,",
            "  path = 'provision_api_key',",
            "): WireProvisionApiKeyResult {",
            "  const record = expectRecord(value, path);",
            "  validateBindingIdentity(record, path);",
            "  expectString(record.profile_id, `${path}.profile_id`);",
            "  const provider = parseWireAuthProvider(record.provider, `${path}.provider`);",
            "  const authMode = parseWireAuthMethod(record.auth_mode, `${path}.auth_mode`);",
            "  validateProviderAuthMethod(provider, authMode, `${path}.auth_mode`);",
            "  expectBoolean(record.has_api_key, `${path}.has_api_key`);",
            "  expectStringArray(record.scopes, `${path}.scopes`);",
            "  return value as WireProvisionApiKeyResult;",
            "}",
            "",
            "export function parseWireAuthProfilesList(",
            "  value: unknown,",
            "  path = 'auth_profiles_list',",
            "): WireAuthProfilesList {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.realm_id, `${path}.realm_id`);",
            "  if (!Array.isArray(record.auth_profiles)) fail(`${path}.auth_profiles`, 'array');",
            "  const authProfiles = record.auth_profiles.map((entry, index) => parseWireAuthProfile(entry, `${path}.auth_profiles[${index}]`));",
            "  if (!Array.isArray(record.backend_profiles)) fail(`${path}.backend_profiles`, 'array');",
            "  const backendProfiles = record.backend_profiles.map((entry, index) => parseWireBackendProfile(entry, `${path}.backend_profiles[${index}]`));",
            "  if (!Array.isArray(record.bindings)) fail(`${path}.bindings`, 'array');",
            "  const bindings = record.bindings.map((entry, index) => [",
            "    parseWireProviderBinding(entry, `${path}.bindings[${index}]`),",
            "    `${path}.bindings[${index}]`,",
            "  ] as const);",
            "  validateWireProviderBindings(",
            "    bindings,",
            "    indexWireProfiles(backendProfiles, `${path}.backend_profiles`, 'backend profile'),",
            "    indexWireProfiles(authProfiles, `${path}.auth_profiles`, 'auth profile'),",
            "  );",
            "  return value as WireAuthProfilesList;",
            "}",
            "",
            "export function parseWireAuthError(value: unknown, path = 'auth_error'): WireAuthError {",
            "  const record = expectRecord(value, path);",
            "  parseLiteral(",
            "    record.kind,",
            "    [",
            "      'missing_secret',",
            "      'unsupported_combination',",
            "      'missing_required_metadata',",
            "      'workspace_mismatch',",
            "      'expired',",
            "      'stale_credential',",
            "      'refresh_required',",
            "      'lease_absent',",
            "      'user_reauth_required',",
            "      'refresh_failed',",
            "      'interactive_login_required',",
            "      'host_owned_unavailable',",
            "      'io',",
            "      'other',",
            "      'credential_access_denied',",
            "      'credential_interaction_required',",
            "      'credential_access_pending',",
            "      'credential_store_unavailable',",
            "      'source_unavailable',",
            "    ],",
            "    `${path}.kind`,",
            "    'wire auth error kind',",
            "  );",
            "  return value as WireAuthError;",
            "}",
            "",
            "export function parseWireAuthStatus(value: unknown, path = 'auth_status'): WireAuthStatus {",
            "  const record = expectRecord(value, path);",
            "  expectString(record.profile_id, `${path}.profile_id`);",
            "  const provider = parseWireAuthProvider(record.provider, `${path}.provider`);",
            "  const authMethod = parseWireAuthMethod(record.auth_method, `${path}.auth_method`);",
            "  validateProviderAuthMethod(provider, authMethod, `${path}.auth_method`);",
            "  parseWireAuthStatusState(record.state, `${path}.state`);",
            "  optionalString(record, 'expires_at', `${path}.expires_at`);",
            "  optionalString(record, 'last_refresh_at', `${path}.last_refresh_at`);",
            "  optionalString(record, 'account_id', `${path}.account_id`);",
            "  if (hasOwn(record, 'last_error') && record.last_error !== null && record.last_error !== undefined) {",
            "    parseWireAuthError(record.last_error, `${path}.last_error`);",
            "  }",
            "  return value as WireAuthStatus;",
            "}",
            "",
            "export function parseWireAuthStatusDetail(",
            "  value: unknown,",
            "  path = 'auth_status_detail',",
            "): WireAuthStatusDetail {",
            "  const record = expectRecord(value, path);",
            "  validateBindingIdentity(record, path);",
            "  expectString(record.profile_id, `${path}.profile_id`);",
            "  const provider = parseWireAuthProvider(record.provider, `${path}.provider`);",
            "  const authMethod = parseWireAuthMethod(record.auth_method, `${path}.auth_method`);",
            "  validateProviderAuthMethod(provider, authMethod, `${path}.auth_method`);",
            "  parseWireAuthStatusState(record.state, `${path}.state`);",
            "  optionalString(record, 'expires_at', `${path}.expires_at`);",
            "  optionalString(record, 'last_refresh_at', `${path}.last_refresh_at`);",
            "  optionalString(record, 'account_id', `${path}.account_id`);",
            "  expectBoolean(record.has_refresh_token, `${path}.has_refresh_token`);",
            "  if (",
            "    hasOwn(record, 'credential_observation') &&",
            "    record.credential_observation !== null &&",
            "    record.credential_observation !== undefined",
            "  ) {",
            "    parseLiteral(",
            "      record.credential_observation,",
            "      ['not_observed', 'owner_busy', 'pending', 'denied', 'interaction_required', 'unavailable'],",
            "      `${path}.credential_observation`,",
            "      'wire credential observation',",
            "    );",
            "  }",
            "  return value as WireAuthStatusDetail;",
            "}",
            "",
            "export function parseCreateProfileParams(params: CreateProfileParams): CreateProfileParams {",
            "  const record = expectRecord(params, 'create_profile.params');",
            "  expectString(record.realm_id, 'create_profile.params.realm_id');",
            "  expectString(record.binding_id, 'create_profile.params.binding_id');",
            "  optionalString(record, 'profile_id', 'create_profile.params.profile_id');",
            "  parseWireAuthMethod(record.auth_method, 'create_profile.params.auth_method');",
            "  expectString(record.secret, 'create_profile.params.secret');",
            "  return params;",
            "}",
            "",
            "export function parseLoginStartParams(params: LoginStartParams): LoginStartParams {",
            "  const record = expectRecord(params, 'login_start.params');",
            "  if (hasOwn(record, 'mcp')) {",
            "    rejectProviderTargetFields(record, 'login_start.params');",
            "    parseWireMcpAuthTarget(record.mcp, 'login_start.params.mcp');",
            "    expectString(record.redirect_uri, 'login_start.params.redirect_uri');",
            "    return params;",
            "  }",
            "  parseWireOAuthProvider(record.provider, 'login_start.params.provider');",
            "  expectString(record.redirect_uri, 'login_start.params.redirect_uri');",
            "  expectString(record.realm_id, 'login_start.params.realm_id');",
            "  expectString(record.binding_id, 'login_start.params.binding_id');",
            "  optionalString(record, 'profile_id', 'login_start.params.profile_id');",
            "  return params;",
            "}",
            "",
            "function rejectProviderTargetFields(record: Record<string, unknown>, path: string): void {",
            "  for (const field of ['provider', 'realm_id', 'binding_id', 'profile_id']) {",
            "    if (hasOwn(record, field)) {",
            "      throw new WebAuthContractError(`${path}.${field}: not allowed with an mcp target`);",
            "    }",
            "  }",
            "}",
            "",
            "export function parseLoginCompleteParams(params: LoginCompleteParams): LoginCompleteParams {",
            "  const record = expectRecord(params, 'login_complete.params');",
            "  expectString(record.code, 'login_complete.params.code');",
            "  expectString(record.state, 'login_complete.params.state');",
            "  expectString(record.redirect_uri, 'login_complete.params.redirect_uri');",
            "  if (hasOwn(record, 'mcp')) {",
            "    rejectProviderTargetFields(record, 'login_complete.params');",
            "    parseWireMcpAuthTarget(record.mcp, 'login_complete.params.mcp');",
            "    return params;",
            "  }",
            "  parseWireOAuthProvider(record.provider, 'login_complete.params.provider');",
            "  expectString(record.code, 'login_complete.params.code');",
            "  expectString(record.state, 'login_complete.params.state');",
            "  expectString(record.redirect_uri, 'login_complete.params.redirect_uri');",
            "  expectString(record.realm_id, 'login_complete.params.realm_id');",
            "  expectString(record.binding_id, 'login_complete.params.binding_id');",
            "  optionalString(record, 'profile_id', 'login_complete.params.profile_id');",
            "  return params;",
            "}",
            "",
            "export function parseDeviceStartParams(params: DeviceStartParams): DeviceStartParams {",
            "  const record = expectRecord(params, 'device_start.params');",
            "  parseWireOAuthProvider(record.provider, 'device_start.params.provider');",
            "  expectString(record.realm_id, 'device_start.params.realm_id');",
            "  expectString(record.binding_id, 'device_start.params.binding_id');",
            "  optionalString(record, 'profile_id', 'device_start.params.profile_id');",
            "  return params;",
            "}",
            "",
            "export function parseDeviceCompleteParams(",
            "  params: DeviceCompleteParams,",
            "): DeviceCompleteParams {",
            "  const record = expectRecord(params, 'device_complete.params');",
            "  parseWireOAuthProvider(record.provider, 'device_complete.params.provider');",
            "  expectString(record.device_code, 'device_complete.params.device_code');",
            "  expectString(record.realm_id, 'device_complete.params.realm_id');",
            "  expectString(record.binding_id, 'device_complete.params.binding_id');",
            "  optionalString(record, 'profile_id', 'device_complete.params.profile_id');",
            "  return params;",
            "}",
            "",
            "export function parseProvisionApiKeyParams(",
            "  params: ProvisionApiKeyParams,",
            "): ProvisionApiKeyParams {",
            "  const record = expectRecord(params, 'provision_api_key.params');",
            "  expectString(record.access_token, 'provision_api_key.params.access_token');",
            "  optionalString(record, 'realm_id', 'provision_api_key.params.realm_id');",
            "  optionalString(record, 'binding_id', 'provision_api_key.params.binding_id');",
            "  optionalString(record, 'profile_id', 'provision_api_key.params.profile_id');",
            "  return params;",
            "}",
            "",
        ]
    )

    _write_generated(output_dir / "auth.ts", "\n".join(lines))


def generate_web_mob_types(schemas: dict, output_dir: Path) -> None:
    output_dir.mkdir(parents=True, exist_ok=True)
    wire_schema = _schema_root_with_nested_defs(schemas.get("wire-types", {}))
    # The helper spawn/fork request contracts live in params.json, and the
    # bounded-result/usage carriers are schema-local $defs on MobHelperResult;
    # look those up through their owning roots so nested refs stay resolvable.
    params_schema = _schema_root_with_nested_defs(schemas.get("params", {}))
    spawn_helper_context = _schema_root_with_local_defs(
        params_schema, _lookup_named_schema(params_schema, "MobSpawnHelperParams")
    )
    helper_result_context = _schema_root_with_local_defs(
        wire_schema, _lookup_named_schema(wire_schema, "MobHelperResult")
    )
    adoption_params_context = _schema_root_with_local_defs(
        wire_schema,
        _lookup_named_schema(wire_schema, "MobAdoptMemberIdentityDeclarationParams"),
    )
    adoption_result_context = _schema_root_with_local_defs(
        wire_schema,
        _lookup_named_schema(wire_schema, "MobAdoptMemberIdentityDeclarationResult"),
    )
    emitted: set[str] = set()
    lines: list[str] = [
        "// Generated mob wire types for @rkat/web",
        "// Source: artifacts/schemas/wire-types.json",
        "",
    ]

    def append_interface(name: str, *, root: dict[str, Any] | None = None) -> None:
        if name in emitted:
            return
        source_root = wire_schema if root is None else root
        schema = _lookup_named_schema(source_root, name)
        if not schema:
            raise KeyError(f"schema for generated web mob type {name} not found")
        properties = schema.get("properties", {}) if isinstance(schema, dict) else {}
        required = set(schema.get("required", [])) if isinstance(schema, dict) else set()
        local_defs = (
            set(schema.get("$defs", {}).keys()) - emitted
            if isinstance(schema, dict)
            else set()
        )
        if root is not None:
            # Names extracted from an owning context resolve refs against that
            # context's $defs; unemitted siblings must widen instead of
            # dangling as named references in the emitted module.
            local_defs |= set(source_root.get("$defs", {}).keys()) - emitted
        schema_root = _schema_root_with_local_defs(source_root, schema)
        lines.append(f"export interface {name} {{")
        for field_name, field_schema in properties.items():
            field_type, optional_by_type = _typescript_type_from_schema(
                schema_root,
                field_schema,
                local_defs,
            )
            optional = "?" if (field_name not in required or optional_by_type) else ""
            lines.append(f"  {field_name}{optional}: {field_type};")
        lines.append("}")
        lines.append("")
        emitted.add(name)

    def append_alias(name: str, *, root: dict[str, Any] | None = None) -> None:
        if name in emitted:
            return
        source_root = wire_schema if root is None else root
        schema = _lookup_named_schema(source_root, name)
        if not schema:
            raise KeyError(f"schema for generated web mob alias {name} not found")
        local_defs = (
            set(schema.get("$defs", {}).keys()) - emitted
            if isinstance(schema, dict)
            else set()
        )
        if root is not None:
            local_defs |= set(source_root.get("$defs", {}).keys()) - emitted
        schema_root = _schema_root_with_local_defs(source_root, schema)
        typed_variants = _one_of_typed_dict_variants(schema_root, schema)
        if typed_variants is not None:
            variant_names: list[str] = []
            discriminator, variant_entries = typed_variants
            discriminator_counts: dict[str, int] = {}
            for discriminator_value, _ in variant_entries:
                discriminator_counts[discriminator_value] = (
                    discriminator_counts.get(discriminator_value, 0) + 1
                )
            for discriminator_value, variant in variant_entries:
                variant_name = _typed_dict_variant_name(
                    name,
                    discriminator_value,
                    discriminator=discriminator,
                    variant=variant,
                    disambiguate=discriminator_counts[discriminator_value] > 1,
                )
                if variant_name in variant_names:
                    raise RuntimeError(
                        f"schema variants for {name} cannot be named uniquely: {variant_name}"
                    )
                variant_names.append(variant_name)
                properties = variant.get("properties", {})
                required = set(variant.get("required", []))
                variant_local_defs = set(variant.get("$defs", {}).keys()) | local_defs
                lines.append(f"export interface {variant_name} {{")
                for field_name, field_schema in properties.items():
                    field_type, _ = _typescript_type_from_schema(
                        schema_root,
                        field_schema,
                        variant_local_defs,
                        inline_objects=True,
                    )
                    optional = "" if field_name in required else "?"
                    lines.append(f"  {field_name}{optional}: {field_type};")
                lines.append("}")
                lines.append("")
            lines.append(f"export type {name} = {' | '.join(variant_names)};")
            lines.append("")
            emitted.add(name)
            return
        alias_type, _ = _typescript_type_from_schema(schema_root, schema, local_defs)
        lines.append(f"export type {name} = {alias_type};")
        lines.append("")
        emitted.add(name)

    def append_string_enum(name: str, const_name: str) -> None:
        if name in emitted:
            return
        schema = _lookup_named_schema(wire_schema, name)
        if not schema:
            raise KeyError(f"schema for generated web mob enum {name} not found")
        values = _schema_string_values(schema)
        if not values:
            raise ValueError(f"generated web mob enum {name} has no string values")
        lines.append(f"export const {const_name} = [")
        lines.extend(f"  {json.dumps(value)}," for value in values)
        lines.append("] as const;")
        lines.append(f"export type {name} = typeof {const_name}[number];")
        lines.append("")
        emitted.add(name)

    append_string_enum(
        "MobSpawnManyFailureCause",
        "MOB_SPAWN_MANY_FAILURE_CAUSES",
    )
    append_alias("WireMobMemberStatus")
    append_alias("WireMemberRef")
    append_alias("WireMemberProgressEvent")
    append_alias("WireMemberRunState")
    append_alias("WireMemberHealthClass")
    append_interface("WireMemberProgressSnapshot")
    append_alias("WireHostRef")
    append_alias("WireReachability")
    append_interface("WireUnreachablePeer")
    append_interface("WirePeerConnectivitySnapshot")
    append_alias("WirePeerConnectivity")
    append_alias("WireNonPortableResourceKind")
    append_interface("WireMemberLifecycleCapabilities")
    append_interface("WireMobLifecycleFailure")
    append_interface("MobStatusResult")
    append_alias("WireMobQuarantineClass")
    append_interface("WireQuarantinedMob")
    lines.append("export interface MobListResult {")
    lines.append("  mobs: MobStatusResult[];")
    lines.append("  quarantined?: WireQuarantinedMob[];")
    lines.append("}")
    lines.append("")
    emitted.add("MobListResult")
    append_interface("MobRespawnResult")
    append_interface("MobEventsResult")
    append_alias("WireHandlingMode")
    append_alias("WireContinuationStatus")
    append_interface("WireContinuationReceipt")
    append_interface("WireMemberInputAdmission")
    append_interface("MobMemberSendResult")
    append_alias("WireWorkExecutionLifecyclePhase")
    append_interface("WireWorkGraphFlowWorkRef")
    append_interface("WireWorkGraphFlowExecutionBinding")
    append_interface("MobFlowStatusResult")
    append_interface("MobRunResult")
    append_alias("BindingId", root=adoption_params_context)
    append_alias("ProfileId", root=adoption_params_context)
    append_alias("RealmId", root=adoption_params_context)
    append_interface("WireAuthBindingRef", root=spawn_helper_context)
    append_alias("WireMobBackendKind", root=spawn_helper_context)
    append_alias("WireMobRuntimeMode", root=spawn_helper_context)
    append_interface("MobSpawnHelperParams", root=params_schema)
    append_interface("MobForkHelperParams", root=params_schema)
    append_alias("MobBoundedHelperResultStatus")
    append_interface("MobBoundedHelperResult")
    append_interface("Usage", root=helper_result_context)
    append_interface("MobHelperResult")
    append_interface("WireResolvedModelCapabilities")
    append_alias("WireMemberPreviewUnavailable")
    append_alias("WireMemberRegistrationHookCall")
    append_alias("WireMemberCustodyRestore")
    append_alias("WireMemberCustodyDeferralCause")
    append_interface("WireMemberCustodyDeferral")
    append_interface("MobMemberStatusResult")
    # The member inbox read (`mob/member_inbox`): every type a later one
    # names precedes it.
    append_alias("WireMemberInboxCompleteness")
    append_alias("WireMemberInboxUnreadCause")
    append_alias("WireMemberInboxItemKind")
    append_alias("WireMemberInboxSender")
    append_interface("WireMemberInboxQueuedRow")
    append_interface("WireMemberInboxInputRow")
    append_alias("WireMemberInboxDeliveredOutcome")
    append_interface("WireMemberInboxDeliveredRow")
    append_alias("WireMemberInboxQueuedPart")
    append_alias("WireMemberInboxInputsPart")
    append_alias("WireMemberInboxDeliveredPart")
    append_alias("WireMemberInboxCountPart")
    append_interface("WireMemberInboxSenderCounts")
    append_interface("MobMemberInboxResult")
    append_interface("MobAppendSystemContextResult")
    append_alias("WireMemberReloadRefusal")
    append_interface("WireMobDestroyMemberRefusal")
    append_interface("WireMobDestroyReport")
    append_interface("WireMobDestroyIncompleteData")
    append_interface("MobLifecycleResult")
    append_alias("ApplicationToolPolicyBinding")
    append_alias("ToolCategoryOverride")
    append_interface("ToolCategoryOverrides")
    append_interface("WireDesiredLocalCallbackTool")
    append_alias("WireCallbackToolSetDeclaration")
    append_alias("WireMemberToolAccessConstraint")
    append_alias("WireMemberToolAccessDeclaration")
    append_interface("WireMemberToolDeclaration")
    append_alias("WireIdentityAdoptionPrecondition", root=adoption_params_context)
    append_alias("WireDesiredSessionAuthorityPolicy", root=adoption_params_context)
    append_interface("WireDesiredSessionTarget", root=adoption_params_context)
    append_alias("WireTrustedPeerIdentity", root=adoption_params_context)
    append_alias("WireDesiredExecution", root=adoption_params_context)
    lines.extend(
        [
            "export interface WireIdentityProfileMemberDeclaration {",
            "  profile_name: string;",
            "  profile_override?: Record<string, unknown> | null;",
            "  model_override?: string | null;",
            "  external_addressable_override?: boolean | null;",
            "  context?: string | null;",
            "  labels?: Record<string, string> | null;",
            "  additional_instructions?: string[] | null;",
            "  system_prompt_override?: Record<string, unknown> | null;",
            "  tool_access_policy?: Record<string, unknown> | null;",
            "  auth_binding?: WireAuthBindingRef | null;",
            "  budget_limits?: Record<string, unknown> | null;",
            "  runtime_mode?: WireMobRuntimeMode | null;",
            "  required_env_keys?: string[];",
            "  required_local_callback_tools?: WireDesiredLocalCallbackTool[];",
            "  execution: WireDesiredExecution;",
            "}",
            "",
        ]
    )
    emitted.add("WireIdentityProfileMemberDeclaration")
    append_interface("WireDesiredIdentityEdge", root=adoption_params_context)
    append_alias("WireIdentityAdoptionOutcome", root=adoption_result_context)
    append_alias("WireIdentityConvergenceMode")
    append_alias("WireIdentityConvergenceCondition")
    append_alias("WireIdentityReconcileDecision")
    append_interface("WireIdentityConvergenceStatus")
    append_alias("WireMemberToolCommitOutcome")
    append_alias("WireIdentityConvergenceResolutionOutcome")
    append_interface("MobMemberToolDeclarationParams")
    append_interface("MobMemberToolDeclarationResult")
    append_interface("MobApplyMemberToolDeclarationParams")
    append_interface("MobApplyMemberToolDeclarationResult")
    append_interface("MobAdoptMemberIdentityDeclarationParams")
    append_interface("MobAdoptMemberIdentityDeclarationResult")
    append_interface("MobResolveIdentityConvergenceBlockParams")
    append_interface("MobResolveIdentityConvergenceBlockResult")

    _write_generated(output_dir / "mob.ts", "\n".join(lines))


def load_available_capabilities(artifacts_dir: Path) -> set[str]:
    """Load available capability IDs from capabilities.json."""
    caps_file = artifacts_dir / "capabilities.json"
    if not caps_file.exists():
        return set()  # All capabilities if no file
    with open(caps_file) as f:
        data = json.load(f)
    # Extract capability IDs from the CapabilityId schema's "enum" array
    cap_schema = data.get("CapabilityId", {})
    enum_values = cap_schema.get("enum", [])
    return set(enum_values)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        help="Repository root to read schemas from (defaults to the workspace root inferred from this script).",
    )
    parser.add_argument(
        "--artifacts-dir",
        type=Path,
        help="Schema artifact directory to read from (defaults to <root>/artifacts/schemas).",
    )
    parser.add_argument(
        "--output-root",
        type=Path,
        help="Root directory under which generated SDK files should be written (defaults to <root>).",
    )
    return parser.parse_args()


def verify_contract_inventory_coverage(
    schemas: dict, py_output: Path, ts_output: Path, baseline_path: Path
) -> None:
    """Close the schema -> SDK-roster direction of the generation ratchet.

    The RPC method catalog (artifacts/schemas/rpc-methods.json) is the contract
    authority for which params/result types exist on the public surface. The
    SDK generation rosters in this file are hand-maintained, so a NEW
    catalog-named type could otherwise ship in schema output without any
    generated SDK exposure. This check derives the required type inventory
    from the catalog and fails closed when a type outside the shrink-only
    grandfather baseline is missing from generated SDK output.
    """
    methods = schemas.get("rpc-methods", {}).get("methods")
    if not isinstance(methods, list):
        print(
            "Error: artifacts/schemas/rpc-methods.json missing or malformed; "
            "cannot verify SDK contract-type inventory coverage.",
            file=sys.stderr,
        )
        sys.exit(1)

    inventory: set[str] = set()
    inventory_sources: dict[str, str] = {}
    for method in methods:
        for key in ("params_type", "result_type"):
            value = method.get(key)
            if not value:
                continue
            # Result unions are catalogued as "A | B"; each arm is a type.
            for part in str(value).split("|"):
                name = part.strip()
                if name:
                    inventory.add(name)
                    inventory_sources.setdefault(name, str(method.get("name", "?")))

    ts_text = (ts_output / "types.ts").read_text()
    py_text = (py_output / "types.py").read_text()

    def covered(name: str) -> bool:
        escaped = re.escape(name)
        ts_ok = re.search(rf"\bexport (interface|type|enum|class) {escaped}\b", ts_text)
        py_ok = re.search(rf"^(class {escaped}\b|{escaped} =|{escaped}:)", py_text, re.M)
        return bool(ts_ok and py_ok)

    missing = {name for name in inventory if not covered(name)}

    baseline_doc = json.loads(baseline_path.read_text())
    baseline = set(baseline_doc.get("grandfathered", []))
    baseline_owner = baseline_doc.get("owner")
    baseline_approved_by = baseline_doc.get("approved_by")
    baseline_expires = baseline_doc.get("expires")
    baseline_max = baseline_doc.get("max_grandfathered")

    new_gaps = sorted(missing - baseline)
    healed = sorted(baseline - missing)
    errors = []
    if not baseline_owner or not isinstance(baseline_owner, str):
        errors.append(f"{baseline_path.name} must declare a non-empty `owner`.")
    if not baseline_approved_by or not isinstance(baseline_approved_by, str):
        errors.append(f"{baseline_path.name} must declare a non-empty `approved_by`.")
    if not isinstance(baseline_max, int) or baseline_max < 0:
        errors.append(f"{baseline_path.name} must declare non-negative integer `max_grandfathered`.")
    elif len(baseline) > baseline_max:
        errors.append(
            f"{baseline_path.name} contains {len(baseline)} grandfathered entries, "
            f"exceeding max_grandfathered={baseline_max}."
        )
    if not isinstance(baseline_expires, str):
        errors.append(f"{baseline_path.name} must declare an ISO date `expires`.")
    else:
        try:
            expires = _dt.date.fromisoformat(baseline_expires)
        except ValueError:
            errors.append(f"{baseline_path.name} has invalid ISO date `expires`: {baseline_expires!r}.")
        else:
            if expires < _dt.date.today():
                errors.append(
                    f"{baseline_path.name} expired on {baseline_expires}; "
                    "promote or remove the grandfathered SDK contract types."
                )
    if new_gaps:
        errors.append(
            "catalog-named contract types are not exposed by generated SDK output "
            "(add them to the generation rosters in tools/sdk-codegen/generate.py):"
        )
        for name in new_gaps:
            errors.append(f"  {name} (catalogued by `{inventory_sources.get(name, '?')}`)")
    if healed:
        errors.append(
            "grandfathered contract types are now covered; remove them from "
            f"{baseline_path.name} (the ratchet only shrinks):"
        )
        errors.extend(f"  {name}" for name in healed)
    if errors:
        print(
            "Error: SDK contract-type inventory coverage check failed:",
            file=sys.stderr,
        )
        for line in errors:
            print(line, file=sys.stderr)
        sys.exit(1)
    print(
        f"Contract-type inventory coverage OK "
        f"({len(inventory) - len(missing)}/{len(inventory)} covered, "
        f"{len(missing)} grandfathered)"
    )


def generate_meta_file_contract(schema: dict, output_root: Path) -> None:
    """Project the service vocabulary used by both Meta SDKs and Console.

    Only the common, typed control operations are in FileCommand. Transport
    endpoints for binary frames and caller lookup belong to the gateway.
    """
    command = schema["FileCommand"]
    response_defs = schema["FileReply"]["$defs"]

    def tags(union: dict, field: str) -> list[str]:
        return [variant["properties"][field]["const"] for variant in union["oneOf"]]

    rights = command["$defs"]["FileRight"]["enum"]
    if rights != response_defs["FileRight"]["enum"]:
        raise ValueError("FileRight differs between request and response")
    vocabulary = [
        ("FILE_RIGHTS", "FileRight", rights),
        ("FILE_OPERATIONS", "FileOperation", tags(command, "op")),
        ("FILE_STATUSES", "FileStatus", tags(response_defs["FileStatus"], "status")),
        ("FILE_ERROR_CODES", "FileErrorCode", schema["FileErrorCode"]["enum"]),
    ]
    header = "Generated from artifacts/schemas/files.json by make regen-schemas."
    limit = f'MAX_CHUNK_BYTES = {schema["max_chunk_bytes"]}'
    py = [f"# {header}", "from typing import Literal, get_args", "", limit]
    ts = [f"// {header}", f"export const {limit};"]
    for constant, name, values in vocabulary:
        if not values or not all(isinstance(v, str) for v in values) or len(set(values)) != len(values):
            raise ValueError(f"Expected unique string values for {name}")
        items = "\n".join(f"    {json.dumps(value)}," for value in values)
        py.extend(["", f"{name} = Literal[\n{items}\n]",
                   f"{constant}: tuple[{name}, ...] = get_args({name})"])
        ts.extend(["", f"export const {constant} = {json.dumps(values)} as const;",
                   f"export type {name} = (typeof {constant})[number];"])
    for path, lines in [
        ("meta/sdk/python/meerkat_meta/_file_contract.py", py),
        ("meta/sdk/typescript/src/file-contract.generated.ts", ts),
        ("meta/console/src/lib/file-contract.generated.ts", ts),
    ]:
        output = output_root / path
        output.parent.mkdir(parents=True, exist_ok=True)
        _write_generated(output, "\n".join(lines) + "\n")


def main():
    args = parse_args()
    root = (args.root or Path(__file__).resolve().parent.parent.parent).resolve()
    artifacts_dir = (args.artifacts_dir or (root / "artifacts" / "schemas")).resolve()
    output_root = (args.output_root or root).resolve()

    if not artifacts_dir.exists():
        print(f"Error: {artifacts_dir} does not exist. Run emit-schemas first.", file=sys.stderr)
        sys.exit(1)

    schemas = load_schemas(artifacts_dir)
    print(f"Loaded {len(schemas)} schema files")

    generate_meta_file_contract(schemas["files"], output_root)
    print("Generated Meta file contracts")

    # Load available capabilities for conditional codegen
    available_caps = load_available_capabilities(artifacts_dir)
    if available_caps:
        print(f"Available capabilities: {sorted(available_caps)}")
    else:
        print("No capabilities.json found; generating full surface")

    # Determine which optional param types to include
    has_comms = "comms" in available_caps or not available_caps
    has_skills = "skills" in available_caps or not available_caps

    # Generate Python
    py_output = output_root / "sdks" / "python" / "meerkat" / "generated"
    generate_python_types(schemas, py_output, has_comms=has_comms, has_skills=has_skills)
    print(f"Generated Python types in {py_output}")
    generate_python_rpc_contracts(schemas, py_output)
    print(f"Generated Python RPC contracts in {py_output}")
    generate_python_event_inventory(schemas, py_output)
    print(f"Generated Python event inventory in {py_output}")
    # Must follow generate_python_types: the event payload module emits only the
    # complement of what types.py already declares, and reads that module to
    # learn it. Reordering these fails closed rather than double-declaring.
    generate_python_event_types(schemas, py_output)
    print(f"Generated Python event payload types in {py_output}")
    generate_python_version_compat(schemas, py_output)
    print(f"Generated Python version compat helper in {py_output}")

    # Generate TypeScript
    ts_output = output_root / "sdks" / "typescript" / "src" / "generated"
    generate_typescript_types(schemas, ts_output, has_comms=has_comms, has_skills=has_skills)
    print(f"Generated TypeScript types in {ts_output}")
    generate_typescript_rpc_contracts(schemas, ts_output)
    print(f"Generated TypeScript RPC contracts in {ts_output}")
    generate_typescript_event_inventory(schemas, ts_output)
    print(f"Generated TypeScript event inventory in {ts_output}")
    # Must follow generate_typescript_types, for the same reason as the Python
    # pair above.
    generate_typescript_event_types(schemas, ts_output)
    print(f"Generated TypeScript event payload types in {ts_output}")
    generate_typescript_version_compat(schemas, ts_output)
    print(f"Generated TypeScript version compat helper in {ts_output}")

    # Generate web event types from the canonical contracts artifact.
    web_events_output = output_root / "sdks" / "web" / "src" / "generated"
    generate_web_event_types(schemas, web_events_output)
    print(f"Generated web event types in {web_events_output}")
    generate_web_mob_types(schemas, web_events_output)
    print(f"Generated web mob types in {web_events_output}")

    # Generate web auth/connection wire contracts from canonical artifacts.
    generate_web_auth_types(schemas, web_events_output)
    print(f"Generated web auth contracts in {web_events_output}")

    # Generate web runtime bootstrap contracts (K21).
    generate_web_runtime_types(web_events_output)
    print(f"Generated web runtime contracts in {web_events_output}")

    # Generate web session façade contracts (K21).
    generate_web_session_types(schemas, web_events_output)
    print(f"Generated web session contracts in {web_events_output}")

    # Ratchet: every catalog-named contract type must be exposed by the
    # generated SDK output (modulo the shrink-only grandfather baseline).
    verify_contract_inventory_coverage(
        schemas,
        py_output,
        ts_output,
        Path(__file__).resolve().parent / "contract-inventory-baseline.json",
    )


if __name__ == "__main__":
    try:
        main()
    except GeneratedNameCollision as collision:
        print(f"error: {collision}", file=sys.stderr)
        sys.exit(1)
