from __future__ import annotations

"""Generated wire types for Meerkat SDK.

Contract version: 0.9.43
"""

import sys
from dataclasses import dataclass, field
from typing import Any, Literal, Optional

if sys.version_info >= (3, 11):
    from typing import NotRequired, Required, TypedDict
else:
    from typing_extensions import NotRequired, Required, TypedDict

from .errors import MeerkatError


CONTRACT_VERSION = "0.9.43"


Value = Any


@dataclass
class WireUsage:
    """Token usage information."""
    input_tokens: int = 0
    output_tokens: int = 0
    total_tokens: int = 0
    cache_creation_tokens: Optional[int] = None
    cache_read_tokens: Optional[int] = None
    reasoning_tokens: Optional[int] = None


@dataclass
class WireTurnUsage(WireUsage):
    """Usage of one provider request, with its accounting."""
    accounting: Optional[dict[str, Any]] = None


@dataclass
class WireRunResult:
    """Run result from agent execution."""
    session_id: str = ''
    session_ref: Optional[str] = None
    text: str = ''
    turns: int = 0
    tool_calls: int = 0
    usage: Optional[WireUsage] = None
    run_usage: Optional[WireUsage] = None
    request_usage: Optional[list[WireTurnUsage]] = None
    terminal_cause_kind: Optional[str] = None
    structured_output: Optional[Any] = None
    extraction_error: Optional[dict[str, Any]] = None
    schema_warnings: Optional[list[Any]] = None
    skill_diagnostics: Optional[dict] = None
    reasoning_effort: Optional[dict[str, Any]] = None


@dataclass
class WireSkillResolutionFailure:
    """A skill a session's build asked for and left out."""
    skill_key: Optional[dict[str, Any]] = None
    reason: Optional[dict[str, Any]] = None


@dataclass
class WireRunAnswer(WireRunResult):
    """Run result and, beside it, the skills the session's build left out."""
    skill_resolution_failures: Optional[list[WireSkillResolutionFailure]] = None


@dataclass
class WireToolResult:
    """Tool result transcript item."""
    tool_use_id: str = ''
    content: Optional[WireToolResultContent] = None
    is_error: Optional[bool] = None
    settlement_failures: list[ToolDispatchSettlementFailure] = field(default_factory=list)


@dataclass
class WireSessionHistory:
    """Paginated transcript page."""
    session_id: str = ''
    session_ref: Optional[str] = None
    message_count: int = 0
    offset: int = 0
    limit: Optional[int] = None
    has_more: bool = False
    messages: list[WireSessionMessage] = field(default_factory=list)


@dataclass
class WireEvent:
    """Event from agent execution stream."""
    session_id: str = ''
    sequence: int = 0
    event: Optional[dict] = None
    contract_version: str = ''


@dataclass
class CapabilityEntry:
    """A single capability status."""
    id: str = ''
    description: str = ''
    status: str = 'available'


@dataclass
class CapabilitiesResponse:
    """Response from capabilities/get."""
    contract_version: str = ''
    capabilities: list[CapabilityEntry] = field(default_factory=list)


@dataclass
class CommsParams:
    """Comms parameters (available because comms capability is compiled)."""
    keep_alive: Optional[bool] = None
    comms_name: Optional[str] = None

    peer_meta: Optional[dict[str, Any]] = None


@dataclass
class SkillsParams:
    """Skills parameters (available because skills capability is compiled)."""
    skills_enabled: bool = False
    skill_refs: list[dict[str, str]] = field(default_factory=list)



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



# Tool result companion contract for LiveBridgeEffectKind.
LiveBridgeEffectKind = Literal['model_computation', 'read_only_memory_snapshot', 'tool_dispatch', 'durable_memory_mutation', 'comms', 'helper_spawn', 'external_io']

# Terminal observation for one consumed live bridge effect authority.
#
# `Unknown` means dispatch began but its physical outcome cannot be proven.
# It is terminal and must never be retried or relabeled as committed.
LiveBridgeEffectOutcome = Literal['committed', 'failed', 'unknown']

# Which configured admission reported a settlement failure.
ToolDispatchAdmissionSource = Literal['configured_gate', 'context_gate', 'authorization_audit']

# Tool result companion contract for ToolDispatchTerminalErrorKind.
ToolDispatchTerminalErrorKind = Literal['not_found', 'unavailable', 'invalid_arguments', 'execution_failed', 'timeout', 'access_denied', 'authorization_refused', 'operation_observation_unavailable', 'operation_authorization_unavailable', 'policy_denied', 'policy_indeterminate', 'other', 'callback_pending', 'confinement_refused', 'hook_denied', 'outcome_uncertain', 'review_unsatisfied', 'review_unavailable', 'hook_launch_refused']

@dataclass
class ToolDispatchSettlementFailure:
    """A diagnostic that accompanies, and never replaces, the physical result.

This contains no error text, tool arguments, credentials or execution
authority. The admission owner retains any exact internal failure and the
selected physical outcome until its generated settlement succeeds."""
    admission_source: ToolDispatchAdmissionSource
    effect_kind: LiveBridgeEffectKind
    failure_kind: ToolDispatchTerminalErrorKind
    physical_outcome: LiveBridgeEffectOutcome


# Stable, caller-visible principal id.
#
# Legacy deserialization preserves previously persisted strings, including
# those rejected by [`Self::new`]. Qualified [`PrincipalRef`] deserialization
# validates the id; migrating unqualified persisted ids is a separate step.
PrincipalId = str

# Exact, opaque trust-domain namespace for a qualified principal id.
#
# Domain ids are not inferred from hostnames or normalized. Constructing one
# validates its syntax, not the caller's authority to assert that domain.
TrustDomainId = str

# Generic principal categories. Product-specific role names belong outside
# core and may be mapped to these typed categories by clients.
PrincipalKind = Literal['human', 'personal_agent', 'shared_agent', 'runtime_host', 'service_account']

# Whether an identity has an explicit trust-domain namespace.
#
# Unqualified identity preserves trusted-embedded and legacy wire contracts;
# it must not be silently assigned a domain for governed use. Qualification
# is identity vocabulary, not proof of authentication or authorization.
class PrincipalQualificationUnqualified(TypedDict, total=False):
    kind: Required[Literal['unqualified']]

class PrincipalQualificationQualified(TypedDict, total=False):
    kind: Required[Literal['qualified']]
    trust_domain_id: Required[TrustDomainId]

PrincipalQualification = PrincipalQualificationUnqualified | PrincipalQualificationQualified

# Generic scope for grants and shared visibility.
class GrantScopeRealm(TypedDict, total=False):
    realm_id: Required[str]
    scope_type: Required[Literal['realm']]

class GrantScopeSession(TypedDict, total=False):
    scope_type: Required[Literal['session']]
    session_id: Required[str]

class GrantScopeMob(TypedDict, total=False):
    mob_id: Required[str]
    scope_type: Required[Literal['mob']]

class GrantScopeAuthBinding(TypedDict, total=False):
    binding_id: Required[BindingId]
    profile_id: NotRequired[Optional[ProfileId]]
    realm_id: Required[RealmId]
    scope_type: Required[Literal['auth_binding']]

class GrantScopeApplication(TypedDict, total=False):
    id: Required[str]
    namespace: Required[str]
    scope_type: Required[Literal['application']]

GrantScope = GrantScopeRealm | GrantScopeSession | GrantScopeMob | GrantScopeAuthBinding | GrantScopeApplication

# Actions that grants may allow. Enforcement sites decide which action is
# needed for a specific operation.
GrantAction = Literal['observe', 'replay_events', 'request_approval', 'decide_approval', 'use_tool', 'manage_runtime'] | Literal['use_auth_binding']

# Typed visibility class for events, artifacts, approvals, or future records.
class VisibilityClassPrivate(TypedDict, total=False):
    principal: Required[PrincipalRef]
    visibility: Required[Literal['private']]

class VisibilityClassScoped(TypedDict, total=False):
    scope: Required[GrantScope]
    visibility: Required[Literal['scoped']]

VisibilityClass = VisibilityClassPrivate | VisibilityClassScoped

@dataclass
class PrincipalRef:
    """Typed principal reference.

Public fields preserve the existing data contract, so an in-memory value
is not proof of valid or authenticated identity. Governed admission must
call [`Self::validate_qualified`] and separately establish caller authority."""
    id: PrincipalId
    kind: PrincipalKind
    qualification: Optional[PrincipalQualification] = None


@dataclass
class ActingOnBehalfOf:
    """Explicit acting-on-behalf-of relationship for audit and policy checks."""
    actor: PrincipalRef
    subject: PrincipalRef


@dataclass
class AuthGrant:
    """A typed grant issued to a principal for a single scope."""
    actions: list[GrantAction]
    principal: PrincipalRef
    scope: GrantScope
    acting_on_behalf_of: Optional[ActingOnBehalfOf] = None


@dataclass
class McpStdioConfig:
    """Stdio transport configuration"""
    command: str
    args: Optional[list[str]] = None
    cwd: Optional[str] = None
    env: Optional[dict[str, str]] = None
    secret_env: Optional[list[str]] = None


@dataclass
class McpHttpConfig:
    """HTTP transport configuration (streamable HTTP or legacy SSE)"""
    url: str
    headers: Optional[dict[str, str]] = None
    oauth_account: Optional[str] = None
    oauth_account_selection: Optional[Any] = None
    transport: Optional[McpHttpTransport] = None


class McpStdioServerConfig(TypedDict, total=False):
    """Typed stdio variant for MCP server configuration."""
    name: Required[str]
    command: Required[str]
    args: NotRequired[list[str]]
    env: NotRequired[dict[str, str]]
    cwd: NotRequired[str]
    connect_timeout_secs: NotRequired[int]
    tool_names: NotRequired[dict[str, str]]


class McpHttpServerConfig(TypedDict, total=False):
    """Typed HTTP variant for MCP server configuration."""
    name: Required[str]
    url: Required[str]
    headers: NotRequired[dict[str, str]]
    transport: NotRequired[McpHttpTransport]
    oauth_account: NotRequired[Optional[str]]
    connect_timeout_secs: NotRequired[int]
    tool_names: NotRequired[dict[str, str]]


McpServerConfig = McpStdioServerConfig | McpHttpServerConfig

@dataclass
class McpAddParams:
    """Request payload for `mcp/add`."""
    server_config: McpServerConfig
    session_id: str
    persisted: Optional[bool] = None


@dataclass
class McpRemoveParams:
    """Request payload for `mcp/remove`."""
    server_name: str
    session_id: str
    persisted: Optional[bool] = None


@dataclass
class McpReloadParams:
    """Request payload for optional `mcp/reload`."""
    session_id: str
    persisted: Optional[bool] = None
    server_name: Optional[str] = None


@dataclass
class McpLiveOpResponse:
    """Response payload for live MCP operations."""
    operation: Literal['add', 'remove', 'reload']
    persisted: bool
    session_id: str
    status: Literal['staged', 'applied', 'rejected']
    applied_at_turn: Optional[int] = None
    server_name: Optional[str] = None


# Canonical skill slug (lowercase, dash-separated).
SkillName = str

# Where a skill was discovered.
SkillScope = Literal['builtin', 'project', 'user']

# Source lifecycle status in the identity registry.
SourceIdentityStatus = Literal['active', 'disabled', 'retired']

# Source transport class used for identity governance.
SourceTransportKind = Literal['embedded', 'filesystem', 'git', 'http', 'stdio']

# Canonical source identifier.
SourceUuid = str

# Canonical typed name for an LLM-callable tool.
#
# The model-facing wire shape is still the provider's string tool name, but
# internal policy, routing, and registry surfaces carry this handle so raw
# strings do not become the tool identity owner.
ToolName = str

# Which tool use the model may or must make on one provider call.
#
# `Auto` is today's behaviour and the default: the model decides, and the
# provider request carries no choice beyond what each adapter always sent.
# Every other variant is lowered to the provider's native tool-choice field.
# A provider or model that cannot honour a requested choice refuses the
# call with a typed unsupported error; a choice is never downgraded to
# `Auto` silently.
class ToolChoiceAuto(TypedDict, total=False):
    mode: Required[Literal['auto']]

class ToolChoiceRequired(TypedDict, total=False):
    mode: Required[Literal['required']]

class ToolChoiceNone(TypedDict, total=False):
    mode: Required[Literal['none']]

class ToolChoiceTool(TypedDict, total=False):
    mode: Required[Literal['tool']]
    name: Required[str]

ToolChoice = ToolChoiceAuto | ToolChoiceRequired | ToolChoiceNone | ToolChoiceTool

@dataclass
class SkillEntry:
    """Wire representation of a skill entry (for list responses)."""
    description: str
    is_active: bool
    key: SkillKey
    name: str
    scope: SkillScope
    source: SkillSourceProvenance
    shadowed_by: Optional[SkillSourceProvenance] = None


@dataclass
class SkillKey:
    """Canonical runtime identity for a skill.

This is the single identity carried across every surface — the wire parses
directly into this struct, tools receive this struct, the registry stores
this struct. There is no slash-delimited string path form."""
    skill_name: SkillName
    source_uuid: SourceUuid


@dataclass
class SkillSourceProvenance:
    """Typed source provenance for a skill entry. `display_name` is presentation
metadata only; `source_uuid` is the stable identity."""
    display_name: str
    fingerprint: str
    source_uuid: SourceUuid
    transport_kind: SourceTransportKind
    status: Optional[SourceIdentityStatus] = None


# Reason a live channel was skipped during config propagation.
class WireLiveHotSwapSkipReasonNoOpOrOverride(TypedDict, total=False):
    kind: Required[Literal['no_op_or_override']]

class WireLiveHotSwapSkipReasonIdentityLookupFailed(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['identity_lookup_failed']]

WireLiveHotSwapSkipReason = WireLiveHotSwapSkipReasonNoOpOrOverride | WireLiveHotSwapSkipReasonIdentityLookupFailed

# Why a live channel refresh failed during config propagation.
class WireLiveChannelRefreshFailureOpenConfigBuildFailed(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['open_config_build_failed']]

class WireLiveChannelRefreshFailureSnapshotVersionFailed(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['snapshot_version_failed']]

class WireLiveChannelRefreshFailureEnqueueFailed(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['enqueue_failed']]

class WireLiveChannelRefreshFailureQueueAcceptanceRejected(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['queue_acceptance_rejected']]

WireLiveChannelRefreshFailure = WireLiveChannelRefreshFailureOpenConfigBuildFailed | WireLiveChannelRefreshFailureSnapshotVersionFailed | WireLiveChannelRefreshFailureEnqueueFailed | WireLiveChannelRefreshFailureQueueAcceptanceRejected

# Why a live channel close failed during config propagation.
class WireLiveChannelCloseFailureSignalFailed(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['signal_failed']]

class WireLiveChannelCloseFailureCloseAuthorityRejected(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['close_authority_rejected']]

class WireLiveChannelCloseFailureCommitHandoffMissing(TypedDict, total=False):
    kind: Required[Literal['commit_handoff_missing']]

class WireLiveChannelCloseFailureHostCommitFailed(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['host_commit_failed']]

WireLiveChannelCloseFailure = WireLiveChannelCloseFailureSignalFailed | WireLiveChannelCloseFailureCloseAuthorityRejected | WireLiveChannelCloseFailureCommitHandoffMissing | WireLiveChannelCloseFailureHostCommitFailed

@dataclass
class WireLiveHotSwapSkip:
    """A live channel that was skipped during config propagation."""
    reason: WireLiveHotSwapSkipReason
    session_id: str


@dataclass
class WireLiveSwapFailure:
    """A live channel whose hot-swap failed during config propagation."""
    error: str
    session_id: str


@dataclass
class WireLiveRefreshFailure:
    """A live channel whose refresh failed during config propagation."""
    failure: WireLiveChannelRefreshFailure
    session_id: str


@dataclass
class WireLiveCloseFailure:
    """A live channel whose close failed during config propagation."""
    failure: WireLiveChannelCloseFailure
    session_id: str


@dataclass
class WireLiveConfigPropagationReport:
    """Typed wire projection of the live-config propagation report."""
    clean: bool
    close_failed: list[WireLiveCloseFailure]
    closed: list[str]
    refresh_failed: list[WireLiveRefreshFailure]
    refreshed: list[str]
    skipped: list[WireLiveHotSwapSkip]
    swap_failed: list[WireLiveSwapFailure]
    swapped: list[str]


@dataclass
class CallbackToolDefinition:
    """Public callback tool definition accepted by `tools/register`.

The server stamps callback provenance itself; clients provide only the
model-facing definition."""
    description: str
    input_schema: Any
    name: ToolName
    execution: Optional[CallbackToolExecution] = None


@dataclass
class ConfigEnvelope:
    """Wire envelope returned by config APIs across surfaces."""
    config: Any
    generation: int
    backend: Optional[str] = None
    instance_id: Optional[str] = None
    realm_id: Optional[str] = None
    resolved_paths: Optional[dict[str, Any]] = None


@dataclass
class ConfigPatchParams:
    """Parameters for the RPC `config/patch` method — RFC-7386 merge-patch
(bare patch or wrapped with an optimistic-concurrency generation)."""
    expected_generation: Optional[int] = None
    patch: Optional[Any] = None


@dataclass
class ConfigWriteResult:
    """Result of a `config/set` or `config/patch` write.

`cfg`-gated off wasm32 alongside `meerkat_core::config_runtime`, which
owns the embedded envelope (the browser runtime serves no config writes)."""
    config: Any
    generation: int
    backend: Optional[str] = None
    instance_id: Optional[str] = None
    live_propagation: Optional[WireLiveConfigPropagationReport] = None
    realm_id: Optional[str] = None
    resolved_paths: Optional[dict[str, Any]] = None


@dataclass
class InterruptResult:
    """Shared interrupt result wire contract (REST and RPC)."""
    interrupted: bool
    result: Literal['interrupted', 'staged_noop']
    session_id: str


@dataclass
class ServerCapabilities:
    """Capabilities returned by the RPC server during `initialize`."""
    contract_version: str
    methods: list[str]
    server_info: dict[str, Any]


@dataclass
class SkillListResponse:
    """Wire response for listing skills with introspection data."""
    skills: list[SkillEntry]


@dataclass
class ToolsRegisterParams:
    """Parameters for `tools/register`."""
    tools: list[CallbackToolDefinition]


@dataclass
class ToolsRegisterResult:
    """Result for `tools/register`."""
    registered: int


@dataclass
class WorkEventsResult:
    """Result envelope for work-event list reads (`workgraph/events`)."""
    events: list[Any]
    event_high_water_mark: Optional[int] = None
    next_after_seq: Optional[int] = None
    truncated: Optional[bool] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkEventsResult":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkEventsResult')
        return cls(
            event_high_water_mark=(_expect_wire_int(data['event_high_water_mark'], 'WorkEventsResult.event_high_water_mark') if data.get('event_high_water_mark') is not None else None),
            events=list(_expect_wire_list(_require_wire_field(data, 'events', 'WorkEventsResult'), 'WorkEventsResult.events')),
            next_after_seq=(_expect_wire_int(data['next_after_seq'], 'WorkEventsResult.next_after_seq') if data.get('next_after_seq') is not None else None),
            truncated=(_expect_wire_bool(data['truncated'], 'WorkEventsResult.truncated') if data.get('truncated') is not None else None),
        )


@dataclass
class WorkItemsResult:
    """Result envelope for work-item list reads (`workgraph/list`, `workgraph/ready`)."""
    items: list[Any]
    anchor_event_seq: Optional[int] = None
    changed_since_anchor: Optional[bool] = None
    next_cursor: Optional[str] = None
    total_items: Optional[int] = None
    truncated: Optional[bool] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkItemsResult":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkItemsResult')
        return cls(
            anchor_event_seq=(_expect_wire_int(data['anchor_event_seq'], 'WorkItemsResult.anchor_event_seq') if data.get('anchor_event_seq') is not None else None),
            changed_since_anchor=(_expect_wire_bool(data['changed_since_anchor'], 'WorkItemsResult.changed_since_anchor') if data.get('changed_since_anchor') is not None else None),
            items=list(_expect_wire_list(_require_wire_field(data, 'items', 'WorkItemsResult'), 'WorkItemsResult.items')),
            next_cursor=(_expect_wire_str(data['next_cursor'], 'WorkItemsResult.next_cursor') if data.get('next_cursor') is not None else None),
            total_items=(_expect_wire_int(data['total_items'], 'WorkItemsResult.total_items') if data.get('total_items') is not None else None),
            truncated=(_expect_wire_bool(data['truncated'], 'WorkItemsResult.truncated') if data.get('truncated') is not None else None),
        )


# Parameters for the RPC `config/set` method — replace the config (bare
# config or wrapped with an optimistic-concurrency generation).
ConfigSetParams = dict[str, Any]

@dataclass
class WireMcpAuthTarget:
    """OAuth-protected MCP server addressed by `auth/login/*` and
`auth/status/get` instead of a provider binding.

`server_name` and `server_url` identify the configured server;
`oauth_account` is the selected account the login must prove (the OIDC
subject for the default account strategy), and `oauth_account_selection`
the configured `discover` or `unverified` mode. Both only name the host
configuration: a value that differs from it is refused, and neither can
select or downgrade a mode. Login is host-driven: the
authorize URL and state are host-channel data and must never reach an
agent, tool result, transcript or log."""
    server_name: str
    server_url: str
    oauth_account: Optional[str] = None
    oauth_account_selection: Optional[Literal['discover', 'unverified']] = None


@dataclass
class WireMcpAuthAttempt:
    """A login attempt pending for an MCP server: a non-secret reference and
its expiry, never the authorize URL or state. The reference names the
attempt for `auth/login/cancel` and grants no flow access."""
    expires_at: str
    phase: Literal['pending']
    ref: str


@dataclass
class WireConnectorSlot:
    """Credential slot of a connector credential: a realm-scoped storage
address chosen by the trusted host. It is not proof of any provider
account; the provider-verified account is reported separately."""
    realm_id: str
    slot_id: str


# Which provider account a connector login must prove.
#
# `known` refuses any other verified account. `discover` admits the login
# with no account and binds the provider-verified account at completion;
# it publishes only into an empty slot.
class WireConnectorAccountSelectionKnown(TypedDict, total=False):
    account: Required[str]
    mode: Required[Literal['known']]

class WireConnectorAccountSelectionDiscover(TypedDict, total=False):
    mode: Required[Literal['discover']]

WireConnectorAccountSelection = WireConnectorAccountSelectionKnown | WireConnectorAccountSelectionDiscover

@dataclass
class WireConnectorAuthTarget:
    """Generic connector OAuth target addressed by `auth/login/start` and
`auth/login/complete`: the slot plus the descriptor facts the attempt is
admitted with. `strategy_id` names an account strategy installed on the
host (`oidc-userinfo-v1` by default). Login is host-driven: the
authorize URL and state are host-channel data and must never reach an
agent, tool result, transcript or log."""
    account_selection: WireConnectorAccountSelection
    client: str
    issuer: str
    resource: str
    scopes: list[str]
    slot: WireConnectorSlot
    strategy_id: str
    client_auth_profile: Optional[str] = None


@dataclass
class WireConnectorVerifiedAccount:
    """The provider account bound to a connector credential, qualified by the
issuer and the strategy that verified it."""
    issuer: str
    strategy_id: str
    subject: str


# What authorizes a connector credential's granted scopes. Assigned by the
# native owner from its own parsed token response, never by a caller.
class WireScopeEvidenceTokenEndpointResponse(TypedDict, total=False):
    kind: Required[Literal['token_endpoint_response']]

class WireScopeEvidenceRetainedOnRefresh(TypedDict, total=False):
    granted_at: Required[str]
    kind: Required[Literal['retained_on_refresh']]

WireScopeEvidence = WireScopeEvidenceTokenEndpointResponse | WireScopeEvidenceRetainedOnRefresh

# Typed reason of an auth error on the RPC and REST surfaces: RPC
# `error.data.reason`, REST body `reason`. Hosts branch on it, never on the
# error text. One native mapping (`HostAuthError::reason`) owns it; the
# existing status codes and RPC error codes are unchanged.
WireAuthErrorReason = Literal['realm_not_found', 'binding_not_found', 'mcp_server_not_configured', 'account_selection_required', 'unknown_strategy', 'device_poll_in_progress', 'device_code_already_admitted', 'device_expiry_invalid', 'missing_scopes', 'slot_occupied', 'slot_account_mismatch', 'slot_context_mismatch', 'slot_mode_mismatch', 'unverified_connector_publication', 'reauth_required', 'configuration_invalid', 'credential_access_denied', 'credential_interaction_required', 'credential_access_pending', 'credential_store_unavailable'] | Literal['invalid_target'] | Literal['binding_invalid'] | Literal['binding_inherited'] | Literal['flow_unsupported'] | Literal['mcp_server_mismatch'] | Literal['attempt_missing'] | Literal['attempt_mismatch'] | Literal['account_mismatch'] | Literal['credential_mismatch'] | Literal['verification_unavailable'] | Literal['authorization_required'] | Literal['callback_unavailable'] | Literal['upstream_failure'] | Literal['infrastructure'] | Literal['commit_unsettled']

# A stable sub-kind of some auth errors, carried beside their `reason`
# for hosts that must act on it. `remote_custody_required` (reason
# `invalid_target`): an attempt started on a registered `https` redirect
# was completed without the handle its start returned, with another one,
# or through a path that cannot carry it, for example after the host or
# the runtime restarted. The attempt stays pending: cancel it by its
# reference and start again. `upstream_timeout` (reason
# `upstream_failure`): a network stage of an MCP login got no answer within
# its bound before the authorization code was sent; nothing was published
# and the attempt is gone, so start again. `upstream_timeout_after_code`
# (reason `upstream_failure`): the same after the code was sent, so it may
# be spent at the provider; any tokens it issued were never stored.
WireAuthErrorDetail = Literal['remote_custody_required', 'upstream_timeout', 'upstream_timeout_after_code']

@dataclass
class WireAuthErrorData:
    """`error.data` of an auth RPC error."""
    reason: WireAuthErrorReason
    detail: Optional[WireAuthErrorDetail] = None


@dataclass
class WireAuthErrorBody:
    """Body of a REST auth endpoint error."""
    error: str
    reason: WireAuthErrorReason
    detail: Optional[WireAuthErrorDetail] = None


# The recorded consent transition a notice reports.
ConsentNoticeKind = Literal['requested', 'approved', 'denied', 'used', 'withdrawn']

# Wire payload for InstructionActivationDisposition.
InstructionActivationDisposition = Any

# Wire payload for InstructionActivationExpectation.
InstructionActivationExpectation = Any

# Wire payload for InstructionActivationId.
InstructionActivationId = Any

# Wire payload for InstructionContentDigest.
InstructionContentDigest = Any

# Wire payload for InstructionKey.
InstructionKey = Any

# Wire payload for InstructionNamespace.
InstructionNamespace = Any

# Wire payload for InstructionRevisionId.
InstructionRevisionId = Any

# Typed event envelope for the generic `session/external_event` and
# `/sessions/{id}/external-events` surfaces.
#
# Not `PartialEq`: the `GenericJson.payload` and
# `PeerResponseTerminal.result` bodies ride as `Box<RawValue>` — opaque
# caller-supplied JSON that never gets pattern-matched at this layer.
# Allow-listed per `dogma-blind-spots` §7.
class SessionExternalEventEnvelopeGenericJson(TypedDict, total=False):
    blocks: NotRequired[Optional[list[WireContentBlock]]]
    event_type: Required[str]
    kind: Required[Literal['generic_json']]
    payload: Required[Any]

class SessionExternalEventEnvelopePeerResponseTerminal(TypedDict, total=False):
    display_name: NotRequired[Optional[PeerName]]
    kind: Required[Literal['peer_response_terminal']]
    peer_id: Required[PeerId]
    request_id: Required[str]
    result: Required[Any]
    status: Required[Literal['completed', 'failed', 'cancelled']]

SessionExternalEventEnvelope = SessionExternalEventEnvelopeGenericJson | SessionExternalEventEnvelopePeerResponseTerminal

# Complete request payload for `session/external_event`.
#
# The event envelope is flattened on the wire, but the session selector is
# part of the RPC method contract and must therefore be present in the
# catalogued params type rather than supplied by an undocumented wrapper
# extension.
class SessionExternalEventParamsGenericJson(TypedDict, total=False):
    idempotency_key: NotRequired[Optional[str]]
    session_id: Required[str]
    blocks: NotRequired[Optional[list[WireContentBlock]]]
    event_type: Required[str]
    kind: Required[Literal['generic_json']]
    payload: Required[Any]

class SessionExternalEventParamsPeerResponseTerminal(TypedDict, total=False):
    idempotency_key: NotRequired[Optional[str]]
    session_id: Required[str]
    display_name: NotRequired[Optional[PeerName]]
    kind: Required[Literal['peer_response_terminal']]
    peer_id: Required[PeerId]
    request_id: Required[str]
    result: Required[Any]
    status: Required[Literal['completed', 'failed', 'cancelled']]

SessionExternalEventParams = SessionExternalEventParamsGenericJson | SessionExternalEventParamsPeerResponseTerminal

# Typed receipt of a run-fenced Stop.
class WireRunStopReceiptStopped(TypedDict, total=False):
    contributors: Required[list[WireRunStopContributor]]
    outcome: Required[Literal['stopped']]
    run_id: Required[str]

class WireRunStopReceiptNotCurrent(TypedDict, total=False):
    current_run_id: NotRequired[Optional[str]]
    outcome: Required[Literal['not_current']]
    run_id: Required[str]

class WireRunStopReceiptNotStoppable(TypedDict, total=False):
    outcome: Required[Literal['not_stoppable']]
    run_id: Required[str]
    state: Required[WireRuntimeState]

WireRunStopReceipt = WireRunStopReceiptStopped | WireRunStopReceiptNotCurrent | WireRunStopReceiptNotStoppable

# Completion class delivered to one contributor of a stopped run.
#
# A batch contributor of a cancelled run receives `cancelled`. An
# unretained durable Steer join is terminalized through the runtime
# termination carrier, so its completion is `runtime_terminated` while its
# committed terminal is `cancelled`: read `terminal` for the lifecycle fact.
WireRunStopCompletion = Literal['completed', 'completed_without_result', 'callback_pending', 'cancelled', 'abandoned', 'abandoned_with_error', 'completed_with_finalization_failure', 'runtime_terminated']

# Typed wire projection of an input's terminal outcome.
WireInputTerminalOutcome = Literal['completed', 'abandoned', 'superseded', 'coalesced', 'cancelled']

# What a compaction request recorded on the session's registration.
#
# `requested`: the session's next compaction check compacts, before the
# next model request of its running turn or of its next run, whatever the
# compaction thresholds would decide. `already_requested`: a request no
# check consumed yet was already recorded; nothing changed, and the next
# check compacts once.
WireCompactionRequestOutcome = Literal['requested', 'already_requested']

# Typed answer of a queued-input recall.
class WireQueuedInputRecallAbandoned(TypedDict, total=False):
    attempt_count: NotRequired[int]
    input_id: Required[str]
    outcome: Required[Literal['abandoned']]

class WireQueuedInputRecallNotQueued(TypedDict, total=False):
    input_id: Required[str]
    outcome: Required[Literal['not_queued']]
    phase: Required[Literal['accepted', 'queued', 'staged', 'applied', 'applied_pending_consumption', 'consumed', 'superseded', 'coalesced', 'abandoned']]
    run_id: NotRequired[Optional[str]]

class WireQueuedInputRecallAlreadyTerminal(TypedDict, total=False):
    input_id: Required[str]
    outcome: Required[Literal['already_terminal']]
    terminal: Required[WireInputTerminalOutcome]

WireQueuedInputRecall = WireQueuedInputRecallAbandoned | WireQueuedInputRecallNotQueued | WireQueuedInputRecallAlreadyTerminal

# `auth/login/device_complete` success body.
class WireDeviceCompleteResultPending(TypedDict, total=False):
    state: Required[Literal['pending']]

class WireDeviceCompleteResultSlowDown(TypedDict, total=False):
    state: Required[Literal['slow_down']]

class WireDeviceCompleteResultAccessDenied(TypedDict, total=False):
    state: Required[Literal['access_denied']]

class WireDeviceCompleteResultExpired(TypedDict, total=False):
    state: Required[Literal['expired']]

class WireDeviceCompleteResultReady(TypedDict, total=False):
    auth_binding: Required[WireAuthBindingRef]
    binding_id: Required[str]
    expires_at: NotRequired[Optional[str]]
    has_refresh_token: Required[bool]
    profile_id: Required[str]
    provider: Required[Literal['anthropic', 'openai', 'google', 'copilot']]
    realm_id: Required[str]
    scopes: Required[list[str]]
    state: Required[Literal['ready']]

WireDeviceCompleteResult = WireDeviceCompleteResultPending | WireDeviceCompleteResultSlowDown | WireDeviceCompleteResultAccessDenied | WireDeviceCompleteResultExpired | WireDeviceCompleteResultReady

# Request payload for `auth/logout`: a provider binding (the original flat
# fields) or an MCP server (`{"mcp": {...}}`).
class AuthLogoutParamsBindingIdParams(TypedDict, total=False):
    binding_id: Required[str]
    profile_id: NotRequired[Optional[str]]
    realm_id: Required[str]

class AuthLogoutParamsMcpLoginTarget(TypedDict, total=False):
    mcp: Required[WireMcpAuthTarget]

AuthLogoutParams = AuthLogoutParamsBindingIdParams | AuthLogoutParamsMcpLoginTarget

# Request payload for `auth/status/get`: a provider binding (the original
# flat fields), an MCP server (`{"mcp": {...}}`) or a connector slot
# (`{"connector": {...}}`).
class AuthStatusParamsBindingIdParams(TypedDict, total=False):
    binding_id: Required[str]
    profile_id: NotRequired[Optional[str]]
    realm_id: Required[str]

class AuthStatusParamsMcpLoginTarget(TypedDict, total=False):
    mcp: Required[WireMcpAuthTarget]

class AuthStatusParamsConnectorSlotTarget(TypedDict, total=False):
    connector: Required[WireConnectorSlot]

AuthStatusParams = AuthStatusParamsBindingIdParams | AuthStatusParamsMcpLoginTarget | AuthStatusParamsConnectorSlotTarget

# Request payload for `auth/login/cancel`: retire the pending attempt
# admitted under `state` for a configured MCP server (`{"mcp": {...}}`) or
# a connector slot (`{"connector": {...}}`), or the MCP attempt named by
# the non-secret `attempt_ref` that `auth/status/get` reports
# (`{"mcp": {...}, "attempt_ref": ...}`).
class LoginCancelParamsMcpLoginCancelParams(TypedDict, total=False):
    mcp: Required[WireMcpAuthTarget]
    state: Required[str]

class LoginCancelParamsMcpLoginCancelAttemptParams(TypedDict, total=False):
    attempt_ref: Required[str]
    mcp: Required[WireMcpAuthTarget]

class LoginCancelParamsConnectorLoginCancelParams(TypedDict, total=False):
    connector: Required[WireConnectorSlot]
    state: Required[str]

LoginCancelParams = LoginCancelParamsMcpLoginCancelParams | LoginCancelParamsMcpLoginCancelAttemptParams | LoginCancelParamsConnectorLoginCancelParams

# Request payload for `auth/login/complete`. For an MCP target, issuer,
# client and resource come from the admitted attempt named by `state`;
# nothing else is echoed. `Debug` redacts `code`, `state` and
# `host_attempt_handle`.
class LoginCompleteParamsProviderLoginTarget(TypedDict, total=False):
    code: Required[str]
    host_attempt_handle: NotRequired[Optional[str]]
    iss: NotRequired[Optional[str]]
    redirect_uri: Required[str]
    state: Required[str]
    binding_id: Required[str]
    profile_id: NotRequired[Optional[str]]
    provider: Required[Literal['anthropic', 'openai', 'google', 'copilot']]
    realm_id: Required[str]

class LoginCompleteParamsMcpLoginTarget(TypedDict, total=False):
    code: Required[str]
    host_attempt_handle: NotRequired[Optional[str]]
    iss: NotRequired[Optional[str]]
    redirect_uri: Required[str]
    state: Required[str]
    mcp: Required[WireMcpAuthTarget]

class LoginCompleteParamsConnectorLoginTarget(TypedDict, total=False):
    code: Required[str]
    host_attempt_handle: NotRequired[Optional[str]]
    iss: NotRequired[Optional[str]]
    redirect_uri: Required[str]
    state: Required[str]
    connector: Required[WireConnectorAuthTarget]

LoginCompleteParams = LoginCompleteParamsProviderLoginTarget | LoginCompleteParamsMcpLoginTarget | LoginCompleteParamsConnectorLoginTarget

# Request payload for `auth/login/start`.
class LoginStartParamsProviderLoginTarget(TypedDict, total=False):
    redirect_uri: Required[str]
    binding_id: Required[str]
    profile_id: NotRequired[Optional[str]]
    provider: Required[Literal['anthropic', 'openai', 'google', 'copilot']]
    realm_id: Required[str]

class LoginStartParamsMcpLoginTarget(TypedDict, total=False):
    redirect_uri: Required[str]
    mcp: Required[WireMcpAuthTarget]

class LoginStartParamsConnectorLoginTarget(TypedDict, total=False):
    redirect_uri: Required[str]
    connector: Required[WireConnectorAuthTarget]

LoginStartParams = LoginStartParamsProviderLoginTarget | LoginStartParamsMcpLoginTarget | LoginStartParamsConnectorLoginTarget

# `auth/logout` result: a provider binding or an MCP server target.
class WireAuthLogoutResultAuthProfileCleared(TypedDict, total=False):
    auth_binding: Required[WireAuthBindingRef]
    binding_id: Required[str]
    cleared: Required[bool]
    profile_id: Required[str]
    realm_id: Required[str]

class WireAuthLogoutResultMcpLoggedOut(TypedDict, total=False):
    cleared: Required[bool]
    mcp: Required[WireMcpAuthTarget]

WireAuthLogoutResult = WireAuthLogoutResultAuthProfileCleared | WireAuthLogoutResultMcpLoggedOut

# `auth/status/get` result: a provider binding status or an MCP status.
class WireAuthStatusResultAuthStatusDetail(TypedDict, total=False):
    account_id: NotRequired[Optional[str]]
    auth_binding: Required[WireAuthBindingRef]
    auth_method: Required[str]
    binding_id: Required[str]
    credential_observation: NotRequired[Optional[Literal['not_observed', 'owner_busy', 'pending', 'denied', 'interaction_required', 'unavailable']]]
    expires_at: NotRequired[Optional[str]]
    has_refresh_token: Required[bool]
    last_refresh_at: NotRequired[Optional[str]]
    profile_id: Required[str]
    provider: Required[str]
    realm_id: Required[str]
    state: Required[Literal['valid', 'expiring', 'expired', 'reauth_required', 'refresh_failed'] | Literal['released'] | Literal['absent'] | Literal['missing_credential']]

class WireAuthStatusResultMcpAuthStatus(TypedDict, total=False):
    account_id: NotRequired[Optional[str]]
    account_verification: Required[Literal['verified', 'unverified', 'legacy']]
    attempt: NotRequired[Optional[WireMcpAuthAttempt]]
    expires_at: NotRequired[Optional[str]]
    mcp: Required[WireMcpAuthTarget]
    phase: Required[Literal['authorized', 'reauth_required'] | Literal['authorization_required']]

class WireAuthStatusResultConnectorAuthStatus(TypedDict, total=False):
    connector: Required[WireConnectorSlot]
    expires_at: NotRequired[Optional[str]]
    has_refresh_token: Required[bool]
    phase: Required[Literal['authorized', 'reauth_required'] | Literal['authorization_required']]
    scope_evidence: NotRequired[Optional[WireScopeEvidence]]
    scopes: NotRequired[list[str]]
    verified_account: NotRequired[Optional[WireConnectorVerifiedAccount]]

WireAuthStatusResult = WireAuthStatusResultAuthStatusDetail | WireAuthStatusResultMcpAuthStatus | WireAuthStatusResultConnectorAuthStatus

# `auth/login/cancel` success body.
class WireLoginCancelledMcpLoginTarget(TypedDict, total=False):
    cancelled: Required[bool]
    mcp: Required[WireMcpAuthTarget]

class WireLoginCancelledConnectorSlotTarget(TypedDict, total=False):
    cancelled: Required[bool]
    connector: Required[WireConnectorSlot]

WireLoginCancelled = WireLoginCancelledMcpLoginTarget | WireLoginCancelledConnectorSlotTarget

# The subject a request names: whose grants it writes or reads. Closed: a
# kind or a field this version does not know is refused, never ignored.
class ToolGrantSubjectSession(TypedDict, total=False):
    kind: Required[Literal['session']]
    session_id: Required[str]

class ToolGrantSubjectIdentity(TypedDict, total=False):
    identity: Required[str]
    kind: Required[Literal['identity']]
    mob_id: Required[str]

ToolGrantSubjectRequest = ToolGrantSubjectSession | ToolGrantSubjectIdentity

# The target a grant request names: one tool name, a built-in tool family,
# whose names the server takes at grant time, or an MCP server. Closed: a
# kind or a field this version does not know is refused, never ignored, so
# a request is never read as wider than it asked.
class ToolGrantTargetTool(TypedDict, total=False):
    kind: Required[Literal['tool']]
    name: Required[str]

class ToolGrantTargetFamily(TypedDict, total=False):
    family: Required[str]
    kind: Required[Literal['family']]

class ToolGrantTargetMcpServer(TypedDict, total=False):
    kind: Required[Literal['mcp_server']]
    server: Required[str]
    tools: NotRequired[Optional[list[str]]]

ToolGrantTargetRequest = ToolGrantTargetTool | ToolGrantTargetFamily | ToolGrantTargetMcpServer

# How long a grant request asks a grant to last beyond its window. Closed: a
# kind or a field this version does not know is refused, never read as a
# window. The kinds are empty structs, so a field is refused as unknown.
class ToolGrantScopeWindow(TypedDict, total=False):
    kind: Required[Literal['window']]

class ToolGrantScopeCurrentRun(TypedDict, total=False):
    kind: Required[Literal['current_run']]

ToolGrantScopeRequest = ToolGrantScopeWindow | ToolGrantScopeCurrentRun

# Whose grant a record names: a session, or (in a later version) a mob
# member's identity.
class WireToolGrantSubjectSession(TypedDict, total=False):
    kind: Required[Literal['session']]
    session_id: Required[str]

class WireToolGrantSubjectIdentity(TypedDict, total=False):
    identity: Required[str]
    kind: Required[Literal['identity']]
    mob_id: Required[str]

class WireToolGrantSubjectUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireToolGrantSubject = WireToolGrantSubjectSession | WireToolGrantSubjectIdentity | WireToolGrantSubjectUnknown

# What a grant record opens: one tool name, a built-in tool family with
# the names the server took for it at grant time, or an MCP server's tools.
class WireToolGrantTargetTool(TypedDict, total=False):
    kind: Required[Literal['tool']]
    name: Required[str]

class WireToolGrantTargetFamily(TypedDict, total=False):
    family: Required[str]
    kind: Required[Literal['family']]
    names: NotRequired[list[str]]

class WireToolGrantTargetMcpServer(TypedDict, total=False):
    kind: Required[Literal['mcp_server']]
    server: Required[str]
    tools: NotRequired[Optional[list[str]]]

class WireToolGrantTargetUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireToolGrantTarget = WireToolGrantTargetTool | WireToolGrantTargetFamily | WireToolGrantTargetMcpServer | WireToolGrantTargetUnknown

# Who issued a grant.
class WireToolGrantIssuerOperator(TypedDict, total=False):
    caller: NotRequired[Optional[str]]
    decision_ref: NotRequired[Optional[str]]
    kind: Required[Literal['operator']]

class WireToolGrantIssuerApproval(TypedDict, total=False):
    approval_id: Required[str]
    kind: Required[Literal['approval']]

class WireToolGrantIssuerUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireToolGrantIssuer = WireToolGrantIssuerOperator | WireToolGrantIssuerApproval | WireToolGrantIssuerUnknown

# How long a grant lasts beyond its window: for its window only, or also
# only as long as one run of its subject session.
class WireToolGrantScopeWindow(TypedDict, total=False):
    kind: Required[Literal['window']]

class WireToolGrantScopeCurrentRun(TypedDict, total=False):
    kind: Required[Literal['current_run']]
    run_id: Required[str]

class WireToolGrantScopeUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireToolGrantScope = WireToolGrantScopeWindow | WireToolGrantScopeCurrentRun | WireToolGrantScopeUnknown

# A grant's status.
WireToolGrantStatus = Literal['active', 'expired', 'revoked', 'requested', 'declined', 'run_ended', 'unknown']

# Which driver observed a grant's expiry or the end of its run.
WireToolGrantExpiryDriver = Literal['timer', 'boundary', 'dispatch', 'read', 'revoke'] | Literal['run'] | Literal['recovery'] | Literal['build'] | Literal['unknown']

# Why a gated call was refused.
WireToolGrantRefusalKind = Literal['required', 'expired', 'revoked', 'unavailable'] | Literal['unknown']

# One audit event of a subject's grants.
class WireToolGrantAuditEventGranted(TypedDict, total=False):
    expires_at_ms: Required[int]
    grant_id: Required[str]
    issuer: Required[WireToolGrantIssuer]
    kind: Required[Literal['granted']]
    reason: NotRequired[Optional[str]]
    scope: NotRequired[WireToolGrantScope]
    target: Required[WireToolGrantTarget]

class WireToolGrantAuditEventExpired(TypedDict, total=False):
    driver: Required[WireToolGrantExpiryDriver]
    expires_at_ms: Required[int]
    grant_id: Required[str]
    kind: Required[Literal['expired']]
    observed_at_ms: Required[int]

class WireToolGrantAuditEventRevoked(TypedDict, total=False):
    actor: NotRequired[Optional[str]]
    grant_id: Required[str]
    kind: Required[Literal['revoked']]
    observed_at_ms: Required[int]
    reason: NotRequired[Optional[str]]

class WireToolGrantAuditEventRefused(TypedDict, total=False):
    call_id: Required[str]
    grant_id: NotRequired[Optional[str]]
    kind: Required[Literal['refused']]
    reason: Required[WireToolGrantRefusalKind]
    run_id: NotRequired[Optional[str]]
    tool: Required[str]

class WireToolGrantAuditEventRunEnded(TypedDict, total=False):
    driver: Required[WireToolGrantExpiryDriver]
    grant_id: Required[str]
    kind: Required[Literal['run_ended']]
    observed_at_ms: Required[int]
    run_id: Required[str]

class WireToolGrantAuditEventUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireToolGrantAuditEvent = WireToolGrantAuditEventGranted | WireToolGrantAuditEventExpired | WireToolGrantAuditEventRevoked | WireToolGrantAuditEventRefused | WireToolGrantAuditEventRunEnded | WireToolGrantAuditEventUnknown

# Whether an identity grant applies to the member's running build.
WireToolGrantApplies = Literal['now', 'not_mounted', 'at_next_build', 'unknown']

# The closed vocabulary of operator-instruction write refusals, as hosts
# and SDKs read it.
InstructionSetErrorCode = Literal['invalid_request', 'digest_mismatch', 'stale_revision', 'revision_conflict', 'unknown_slot', 'slot_limit_exceeded', 'body_too_large', 'active_set_budget_exceeded', 'owned_by_mob', 'owned_by_session', 'owned_by_other_mob', 'slot_managed_by_activation', 'durability_unavailable', 'mob_terminal', 'malformed_instruction_history', 'prepared_authorization_required']

# Whether a slot's body applies: `Active`, or `Absent` (revoked, or not
# targeted at this agent).
InstructionEffect = Literal['absent', 'active']

# Whether an entry carries the changes since the previous entry (appended
# at a fresh run start) or the whole active set (a compaction fold).
InstructionEntryKind = Literal['delta', 'snapshot']

# Wire payload for WireInstructionPendingReason.
WireInstructionPendingReason = Literal['awaiting_run_start', 'leading_prefix_only_lowering', 'lowering_unavailable', 'session_unborn', 'delivery_owed']

# Wire payload for WireInstructionBlockReason.
WireInstructionBlockReason = Literal['member_host_unsupported', 'slot_managed_by_activation', 'durability_unavailable', 'owned_by_session', 'owned_by_other_mob']

# Wire payload for WireInstructionResidency.
WireInstructionResidency = Literal['live', 'dormant', 'unborn']

# Wire payload for WireInstructionLowering.
WireInstructionLowering = Literal['mid_conversation', 'leading_prefix_only', 'unavailable']

# What a session-owned write or revoke did.
WireSessionInstructionDisposition = Literal['recorded', 'duplicate']

# What a mob operator-instruction write or revoke did.
WireMobInstructionDisposition = Literal['committed', 'duplicate']

# Which members of a mob an operator instruction targets: every member, the
# members of one profile, or one member (alone, or with the forks of its
# fork family). A target is a predicate over the roster: a profile or
# member that does not exist yet selects nobody until it does. A target
# refuses a field its kind does not have (`Mob` is a struct variant for
# that: serde lets a unit variant ignore extra fields), so a member or
# profile name sent with the wrong kind never widens a write to every
# member.
class WireInstructionTargetMob(TypedDict, total=False):
    kind: Required[Literal['mob']]

class WireInstructionTargetProfile(TypedDict, total=False):
    kind: Required[Literal['profile']]
    profile: Required[str]

class WireInstructionTargetMember(TypedDict, total=False):
    agent_identity: Required[str]
    include_forks: NotRequired[bool]
    kind: Required[Literal['member']]

WireInstructionTarget = WireInstructionTargetMob | WireInstructionTargetProfile | WireInstructionTargetMember

# A slot's state for one member or session.
class WireInstructionSlotStateEffective(TypedDict, total=False):
    state: Required[Literal['effective']]

class WireInstructionSlotStatePending(TypedDict, total=False):
    reason: Required[WireInstructionPendingReason]
    state: Required[Literal['pending']]

class WireInstructionSlotStateBlocked(TypedDict, total=False):
    reason: Required[WireInstructionBlockReason]
    state: Required[Literal['blocked']]

class WireInstructionSlotStateNotTargeted(TypedDict, total=False):
    state: Required[Literal['not_targeted']]

WireInstructionSlotState = WireInstructionSlotStateEffective | WireInstructionSlotStatePending | WireInstructionSlotStateBlocked | WireInstructionSlotStateNotTargeted

# Who owns a session's recorded operator-instruction target.
class WireInstructionTargetOwnerUnowned(TypedDict, total=False):
    kind: Required[Literal['unowned']]

class WireInstructionTargetOwnerSession(TypedDict, total=False):
    kind: Required[Literal['session']]

class WireInstructionTargetOwnerMob(TypedDict, total=False):
    agent_identity: Required[str]
    kind: Required[Literal['mob']]
    mob_id: Required[str]

WireInstructionTargetOwner = WireInstructionTargetOwnerUnowned | WireInstructionTargetOwnerSession | WireInstructionTargetOwnerMob

# A member's delivery state.
class WireMemberInstructionDeliveryStateCurrent(TypedDict, total=False):
    state: Required[Literal['current']]

class WireMemberInstructionDeliveryStateOwed(TypedDict, total=False):
    generation: Required[int]
    last_failure: NotRequired[Optional[str]]
    state: Required[Literal['owed']]

class WireMemberInstructionDeliveryStateBlocked(TypedDict, total=False):
    reason: Required[WireInstructionBlockReason]
    state: Required[Literal['blocked']]

WireMemberInstructionDeliveryState = WireMemberInstructionDeliveryStateCurrent | WireMemberInstructionDeliveryStateOwed | WireMemberInstructionDeliveryStateBlocked

# Whether a member's committed session state could be read. An unreadable
# member keeps its row with the reason; nothing of its session is
# reported, and the page still answers.
class WireInstructionEffectiveReadOk(TypedDict, total=False):
    status: Required[Literal['ok']]

class WireInstructionEffectiveReadUnreadable(TypedDict, total=False):
    reason: Required[str]
    status: Required[Literal['unreadable']]

WireInstructionEffectiveRead = WireInstructionEffectiveReadOk | WireInstructionEffectiveReadUnreadable

# Where a session stands with one guidance.
WireGuidanceStatus = Literal['given', 'deferred', 'unavailable', 'not_applicable']

# How a session was given a guidance.
WireGuidanceRoad = Literal['birth', 'run_start']

# Why a guidance that is due has not been given (`deferred`) or cannot be
# given (`unavailable`).
WireGuidanceReason = Literal['awaiting_run_start', 'folded', 'governed_host', 'skills_unavailable', 'unresolved', 'awaiting_first_run']

# Who a presenter showed a rendering to. Closed.
class DecisionAudienceApprover(TypedDict, total=False):
    approver_id: Required[str]
    kind: Required[Literal['approver']]

class DecisionAudienceReviewer(TypedDict, total=False):
    kind: Required[Literal['reviewer']]
    reviewer: Required[str]

DecisionAudienceRequest = DecisionAudienceApprover | DecisionAudienceReviewer

# Where a decision stands.
WireDecisionPhase = Literal['open', 'approved', 'rejected', 'expired', 'withdrawn', 'executed', 'execution_refused', 'unknown']

# Who decides an open decision now.
WireDecisionStage = Literal['human', 'review', 'unknown']

# Where the requester notice of a decision stands.
WireDecisionNoticeState = Literal['not_required', 'not_due', 'owed', 'delivered', 'failed', 'unknown']

# What a decision notice reports.
WireDecisionNoticeEvent = Literal['presented', 'unknown']

# Who decided a decision.
WireDecisionTier = Literal['human', 'review', 'unknown']

# How the human who decided was authenticated on the decision event.
WireDecisionAssurance = Literal['person_authenticated', 'service_credential', 'device_trusted', 'unknown']

# A reviewer's verdict.
WireDecisionReviewVerdict = Literal['allow', 'deny', 'escalate', 'unknown']

# Who a recorded presentation was shown to.
class WirePresentationAudienceApprover(TypedDict, total=False):
    approver_id: Required[str]
    kind: Required[Literal['approver']]

class WirePresentationAudienceReviewer(TypedDict, total=False):
    kind: Required[Literal['reviewer']]
    reviewer: Required[str]

class WirePresentationAudienceUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WirePresentationAudience = WirePresentationAudienceApprover | WirePresentationAudienceReviewer | WirePresentationAudienceUnknown

# The answer to one question an agent asked a person.
class WireAskUserAnswerChoice(TypedDict, total=False):
    choice_id: Required[str]
    kind: Required[Literal['choice']]

class WireAskUserAnswerFreeText(TypedDict, total=False):
    kind: Required[Literal['free_text']]
    text: Required[str]

class WireAskUserAnswerUnanswered(TypedDict, total=False):
    kind: Required[Literal['unanswered']]

class WireAskUserAnswerUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireAskUserAnswer = WireAskUserAnswerChoice | WireAskUserAnswerFreeText | WireAskUserAnswerUnanswered | WireAskUserAnswerUnknown

@dataclass
class WireAskUserQuestionAnswer:
    """One question's answer in a [`WireDecisionAnswer::AskUser`]."""
    answer: WireAskUserAnswer
    question_id: str


# The typed answer a person gave with an approving decision, for a kind
# that asks one. It is data of the decision's evidence, never text.
class WireDecisionAnswerAskUser(TypedDict, total=False):
    answers: Required[list[WireAskUserQuestionAnswer]]
    kind: Required[Literal['ask_user']]

class WireDecisionAnswerUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireDecisionAnswer = WireDecisionAnswerAskUser | WireDecisionAnswerUnknown

# The durable evidence a decision was decided with. An authentication
# scope is never projected.
class WireDecisionEvidenceHuman(TypedDict, total=False):
    answer: NotRequired[Optional[WireDecisionAnswer]]
    approve: Required[bool]
    approver_id: Required[str]
    assurance: Required[WireDecisionAssurance]
    decider: Required[str]
    event_ref: Required[str]
    ingress: Required[str]
    kind: Required[Literal['human']]
    observed_at_ms: NotRequired[Optional[int]]
    presentation: NotRequired[Optional[dict[str, Any]]]
    presented_digest: Required[str]
    reason: NotRequired[Optional[str]]

class WireDecisionEvidenceReview(TypedDict, total=False):
    feedback: NotRequired[Optional[str]]
    kind: Required[Literal['review']]
    origin_session: Required[str]
    presented_digest: Required[str]
    reviewer: Required[str]
    verdict: Required[WireDecisionReviewVerdict]
    verdict_call_ref: Required[str]

class WireDecisionEvidenceUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireDecisionEvidence = WireDecisionEvidenceHuman | WireDecisionEvidenceReview | WireDecisionEvidenceUnknown

# Why a decision refused a call. Closed: a refusal bears authority, so a
# client never reads one it does not know as another.
class WireDecisionRefusalInvalidWindow(TypedDict, total=False):
    kind: Required[Literal['invalid_window']]

class WireDecisionRefusalSelfReview(TypedDict, total=False):
    kind: Required[Literal['self_review']]

class WireDecisionRefusalHoldConflict(TypedDict, total=False):
    kind: Required[Literal['hold_conflict']]

class WireDecisionRefusalNotOpen(TypedDict, total=False):
    kind: Required[Literal['not_open']]

class WireDecisionRefusalExpired(TypedDict, total=False):
    kind: Required[Literal['expired']]

class WireDecisionRefusalSubjectChanged(TypedDict, total=False):
    kind: Required[Literal['subject_changed']]

class WireDecisionRefusalPresentationIncomplete(TypedDict, total=False):
    kind: Required[Literal['presentation_incomplete']]

class WireDecisionRefusalWrongAudience(TypedDict, total=False):
    kind: Required[Literal['wrong_audience']]

class WireDecisionRefusalReviewStage(TypedDict, total=False):
    kind: Required[Literal['review_stage']]

class WireDecisionRefusalHumanStage(TypedDict, total=False):
    kind: Required[Literal['human_stage']]

class WireDecisionRefusalEvidenceRequired(TypedDict, total=False):
    kind: Required[Literal['evidence_required']]

class WireDecisionRefusalNotEligible(TypedDict, total=False):
    kind: Required[Literal['not_eligible']]

class WireDecisionRefusalSelfApproval(TypedDict, total=False):
    kind: Required[Literal['self_approval']]

class WireDecisionRefusalWrongReviewer(TypedDict, total=False):
    kind: Required[Literal['wrong_reviewer']]

class WireDecisionRefusalNotRequester(TypedDict, total=False):
    kind: Required[Literal['not_requester']]

class WireDecisionRefusalNotApproved(TypedDict, total=False):
    kind: Required[Literal['not_approved']]

class WireDecisionRefusalBindingMismatch(TypedDict, total=False):
    kind: Required[Literal['binding_mismatch']]

class WireDecisionRefusalNotAuthorized(TypedDict, total=False):
    kind: Required[Literal['not_authorized']]

class WireDecisionRefusalSettlementOwed(TypedDict, total=False):
    kind: Required[Literal['settlement_owed']]

class WireDecisionRefusalNotOwed(TypedDict, total=False):
    kind: Required[Literal['not_owed']]

class WireDecisionRefusalDecidedBeforePresentation(TypedDict, total=False):
    kind: Required[Literal['decided_before_presentation']]

WireDecisionRefusal = WireDecisionRefusalInvalidWindow | WireDecisionRefusalSelfReview | WireDecisionRefusalHoldConflict | WireDecisionRefusalNotOpen | WireDecisionRefusalExpired | WireDecisionRefusalSubjectChanged | WireDecisionRefusalPresentationIncomplete | WireDecisionRefusalWrongAudience | WireDecisionRefusalReviewStage | WireDecisionRefusalHumanStage | WireDecisionRefusalEvidenceRequired | WireDecisionRefusalNotEligible | WireDecisionRefusalSelfApproval | WireDecisionRefusalWrongReviewer | WireDecisionRefusalNotRequester | WireDecisionRefusalNotApproved | WireDecisionRefusalBindingMismatch | WireDecisionRefusalNotAuthorized | WireDecisionRefusalSettlementOwed | WireDecisionRefusalNotOwed | WireDecisionRefusalDecidedBeforePresentation

# The typed `data` of a `decision/*` error. Closed, like the refusals it
# carries.
class WireDecisionErrorDataDecisionRefused(TypedDict, total=False):
    decision_refusal: Required[WireDecisionRefusal]
    kind: Required[Literal['decision_refused']]

class WireDecisionErrorDataDecisionNotFound(TypedDict, total=False):
    kind: Required[Literal['decision_not_found']]

class WireDecisionErrorDataDecisionUnreadable(TypedDict, total=False):
    kind: Required[Literal['decision_unreadable']]

class WireDecisionErrorDataCandidateLaunch(TypedDict, total=False):
    kind: Required[Literal['candidate_launch']]

class WireDecisionErrorDataNoDecisionStore(TypedDict, total=False):
    kind: Required[Literal['no_decision_store']]

WireDecisionErrorData = WireDecisionErrorDataDecisionRefused | WireDecisionErrorDataDecisionNotFound | WireDecisionErrorDataDecisionUnreadable | WireDecisionErrorDataCandidateLaunch | WireDecisionErrorDataNoDecisionStore

# Tagged skill reference for session and turn requests.
class WireSkillRef(TypedDict, total=False):
    skill_name: Required[SkillName]
    source_uuid: Required[SourceUuid]
    kind: Required[Literal['structured']]


@dataclass
class ActivateInstructionParams:
    """Request payload for `session/activate_instruction`."""
    activation: dict[str, Any]
    session_id: str


@dataclass
class ApprovalDecideParams:
    """`approval/decide` parameters."""
    actor: str
    approval_id: str
    decision: Literal['approve', 'deny']
    provenance: Optional[Any] = None
    reason: Optional[str] = None


@dataclass
class ApprovalGetParams:
    """`approval/get` parameters."""
    approval_id: str


@dataclass
class ApprovalListParams:
    """`approval/list` parameters."""
    filter: Optional[dict[str, Any]] = None


@dataclass
class ApprovalListResult:
    """`approval/list` result."""
    approvals: list[dict[str, Any]]


@dataclass
class ApprovalRecord:
    """Durable approval record."""
    allowed_decisions: list[Literal['approve', 'deny']]
    approval_id: str
    created_at: str
    metadata: dict[str, Any]
    owner: dict[str, Any]
    proposed_action: dict[str, Any]
    requester: str
    resource: dict[str, Any]
    risk: Literal['low', 'medium', 'high', 'critical']
    status: Literal['pending', 'approved', 'denied', 'expired', 'cancelled']
    updated_at: str
    consent: Optional[dict[str, Any]] = None
    decision: Optional[dict[str, Any]] = None
    expires_at: Optional[str] = None
    request_body: Optional[Any] = None
    request_provenance: Optional[Any] = None


@dataclass
class ApprovalRequestParams:
    """`approval/request` parameters."""
    allowed_decisions: list[Literal['approve', 'deny']]
    owner: dict[str, Any]
    proposed_action: dict[str, Any]
    requester: str
    resource: dict[str, Any]
    risk: Literal['low', 'medium', 'high', 'critical']
    expires_at: Optional[str] = None
    metadata: Optional[dict[str, Any]] = None
    request_body: Optional[Any] = None
    request_provenance: Optional[Any] = None


@dataclass
class ArchiveSessionParams:
    """Parameters for `session/archive`."""
    session_id: str


@dataclass
class ArtifactDownloadParams:
    """Request payload for ArtifactDownloadParams."""
    artifact_id: str
    expected_media_type: Optional[str] = None


@dataclass
class ArtifactDownloadResult:
    """Wire payload for ArtifactDownloadResult."""
    payload: dict[str, Any]
    record: dict[str, Any]


@dataclass
class ArtifactIdParams:
    """Request payload for ArtifactIdParams."""
    artifact_id: str


@dataclass
class ArtifactListParams:
    """Request payload for ArtifactListParams."""
    label_equals: Optional[dict[str, str]] = None
    session_id: Optional[str] = None


@dataclass
class ArtifactListResult:
    """Wire payload for ArtifactListResult."""
    artifacts: list[dict[str, Any]]


@dataclass
class ArtifactRecord:
    """Stable artifact record."""
    artifact_id: str
    artifact_type: Literal['text', 'log', 'command_output', 'diff', 'patch', 'generated_file', 'test_report', 'screenshot', 'image', 'json', 'binary'] | dict[str, str]
    content_handle: BlobRef | dict[str, Any]
    created_at: str
    handle: dict[str, Any]
    media_type: str
    size_bytes: int
    title: str
    hash: Optional[str] = None
    metadata: Optional[dict[str, Any]] = None
    owner: Optional[dict[str, Any]] = None
    producer: Optional[str] = None
    provenance: Optional[dict[str, str]] = None


@dataclass
class BindingIdParams:
    """Request payload for binding-scoped auth methods."""
    binding_id: str
    realm_id: str
    profile_id: Optional[str] = None


@dataclass
class BlobGetParams:
    """Parameters for `blob/get`."""
    blob_id: str


@dataclass
class BlobPayload:
    """Resolved blob bytes returned by the blob store."""
    blob_id: BlobId
    data: str
    media_type: str


@dataclass
class ConsentNoticeParams:
    """`approval/consent_notice` parameters: one recorded transition of an R3
human consent approval, delivered to the connection that serves its
approver after the approval owner released its locks. It names the
approval and the tool call and grants nothing: an `approved` notice
executes nothing, and only a fresh explicit attempt of the retained call
spends the consent. A `requested` notice carries the approval's
presentation."""
    approval_id: str
    kind: ConsentNoticeKind
    tool_call_id: str
    presentation: Optional[dict[str, Any]] = None


@dataclass
class ConsentPresentationParams:
    """What a `requested` consent notice asks its approver to decide: the
approval owner's own record of it, as issued. It names the exact action
(its kind, the tool and the call's arguments), its risk, the account the
operation acts with and the mandate it runs under (each as the
operation's owners stated it; absent when they stated none), the weakest
approver assurance the owner's rule accepts and the approval's expiry. It
is shown only on the connection that serves the approver, before any
decision, and grants nothing."""
    accepted_assurance: Literal['device_trusted', 'person_authenticated']
    action: dict[str, Any]
    expires_at: str
    risk: Literal['low', 'medium', 'high', 'critical']
    account: Optional[str] = None
    mandate: Optional[str] = None


@dataclass
class CreateProfileParams:
    """Request payload for `auth/profile/create`."""
    auth_method: str
    binding_id: str
    realm_id: str
    secret: str
    profile_id: Optional[str] = None


@dataclass
class CreateScheduleRequest:
    """Request payload for schedule/create: a schedule's definition."""
    target: dict[str, Any]
    trigger: dict[str, Any]
    description: Optional[str] = None
    labels: Optional[dict[str, str]] = None
    misfire_policy: Optional[dict[str, Any]] = None
    missing_target_policy: Optional[Literal['skip', 'mark_misfired']] = None
    name: Optional[str] = None
    overlap_policy: Optional[Literal['allow_concurrent', 'skip_if_running']] = None
    planning_horizon_days: Optional[int] = None
    planning_horizon_occurrences: Optional[int] = None
    expires_at_utc: Optional[str] = None
    overdue: Optional[Literal['each', 'latest_only']] = None
    read_at_wake: Optional[list[dict[str, Any]]] = None
    condition: Optional[str] = None
    successor: Optional[str] = None


# Parameters for `session/create`.
#
# Mirrors the fields of `AgentBuildConfig` that are relevant for session
# creation via the JSON-RPC surface. Optional fields default to `None`/`false`
# so callers only need to provide `prompt`.
class CreateSessionParams(TypedDict, total=False):
    additional_instructions: NotRequired[Optional[list[str]]]
    app_context: NotRequired[Any]
    auth_binding: NotRequired[Optional[WireAuthBindingRef]]
    budget_limits: NotRequired[Optional[BudgetLimits]]
    comms_name: NotRequired[Optional[str]]
    enable_builtins: NotRequired[Optional[bool]]
    enable_memory: NotRequired[Optional[bool]]
    enable_mob: NotRequired[Optional[bool]]
    enable_schedule: NotRequired[Optional[bool]]
    enable_shell: NotRequired[Optional[bool]]
    enable_web_search: NotRequired[Optional[bool]]
    enable_workgraph: NotRequired[Optional[bool]]
    external_tools: NotRequired[Optional[list[dict[str, Any]]]]
    grant_gated_tools: NotRequired[Optional[WireGrantGatedTools]]
    hooks_override: NotRequired[Optional[dict[str, Any]]]
    initial_turn: NotRequired[Optional[Literal['run_immediately', 'deferred']]]
    injected_context: NotRequired[Optional[list[ContentInput]]]
    keep_alive: NotRequired[bool]
    labels: NotRequired[Optional[dict[str, str]]]
    max_tokens: NotRequired[Optional[int]]
    model: NotRequired[Optional[str]]
    output_schema: NotRequired[Any]
    peer_meta: NotRequired[Optional[dict[str, Any]]]
    preload_skills: NotRequired[Optional[list[SkillKey]]]
    prompt: Required[ContentInput]
    provider: NotRequired[Optional[str]]
    provider_params: NotRequired[Optional[dict[str, Any]]]
    reasoning_effort: NotRequired[Optional[Literal['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']]]
    session_events: NotRequired[Optional[bool]]
    shell_env: NotRequired[Optional[dict[str, str]]]
    skill_refs: NotRequired[Optional[list[WireSkillRef]]]
    structured_output_retries: NotRequired[Optional[int]]
    system_prompt: NotRequired[Optional[str | dict[str, Literal['disable']]]]
    tool_filter: NotRequired[Optional[WireToolFilter]]
    transient_turn_context: NotRequired[Optional[str]]


@dataclass
class DeferredCreateResult:
    """Result for deferred `session/create` (no turn executed)."""
    session_id: str
    session_ref: Optional[str] = None


@dataclass
class DeviceCompleteParams:
    """Request payload for `auth/login/device_complete`."""
    binding_id: str
    device_code: str
    provider: Literal['anthropic', 'openai', 'google', 'copilot']
    realm_id: str
    profile_id: Optional[str] = None


@dataclass
class DeviceStartParams:
    """Request payload for `auth/login/device_start`."""
    binding_id: str
    provider: Literal['anthropic', 'openai', 'google', 'copilot']
    realm_id: str
    profile_id: Optional[str] = None


@dataclass
class EventsLatestCursorParams:
    """Parameters for `events/latest_cursor`."""
    scope: dict[str, Any]


@dataclass
class EventsLatestCursorResult:
    """Result for `events/latest_cursor`."""
    contract_version: ContractVersion
    cursor: dict[str, Any]


@dataclass
class EventsListSinceParams:
    """Parameters for `events/list_since`."""
    scope: dict[str, Any]
    cursor: Optional[dict[str, Any]] = None
    limit: Optional[int] = None


@dataclass
class EventsListSinceResult:
    """Result for `events/list_since`."""
    contract_version: ContractVersion
    from_cursor: dict[str, Any]
    has_more: bool
    latest_cursor: dict[str, Any]
    scope: dict[str, Any]
    events: Optional[list[dict[str, Any]]] = None


@dataclass
class EventsSnapshotParams:
    """Parameters for `events/snapshot`."""
    scope: dict[str, Any]


@dataclass
class EventsSnapshotResult:
    """Result for `events/snapshot`."""
    contract_version: ContractVersion
    cursor: dict[str, Any]
    scope: dict[str, Any]
    snapshot: dict[str, Any]


@dataclass
class ExportAtifParams:
    """Parameters for `session/export_atif`.

The result is the ATIF trajectory document itself; its schema authority is
the ATIF interchange format (owned by `meerkat-atif`), so it is carried as
an untyped `Value` on the wire."""
    session_id: str
    agent_name: Optional[str] = None
    agent_version: Optional[str] = None
    model_name: Optional[str] = None


@dataclass
class ForkSessionAtParams:
    """Request payload for `session/fork_at`."""
    message_index: int
    session_id: str
    inherited_instructions: Optional[Literal['require_explicit_activation', 'reactivate_inherited', 'refuse']] = None
    running_behavior: Optional[Literal['reject']] = None
    tool_access_policy: Optional[WireToolAccessPolicy] = None


@dataclass
class ForkSessionReplaceParams:
    """Request payload for `session/fork_replace`.

`replacement` rides as the typed `WireTranscriptReplacement` mirror so
the emitted JSON schema is the closed replacement enum rather than a bare
`serde_json::Value`. The consuming surface lowers it into the core
[`TranscriptReplacement`] via `WireTranscriptReplacement::into_core`."""
    message_index: int
    replacement: WireTranscriptReplacement
    session_id: str
    inherited_instructions: Optional[Literal['require_explicit_activation', 'reactivate_inherited', 'refuse']] = None
    running_behavior: Optional[Literal['reject']] = None
    tool_access_policy: Optional[WireToolAccessPolicy] = None


@dataclass
class HelpRequest:
    """Request body for dedicated help surfaces."""
    question: str
    execution_mode: Optional[Literal['explain_only', 'plan_execution']] = None
    max_tokens: Optional[int] = None
    model: Optional[str] = None
    prompt: Optional[str] = None
    provider: Optional[str] = None


@dataclass
class HelpResponse:
    """Canonical run result for wire protocol."""
    session_id: str
    text: str
    tool_calls: int
    turns: int
    usage: WireUsage
    extraction_error: Optional[dict[str, Any]] = None
    reasoning_effort: Optional[dict[str, Any]] = None
    request_usage: Optional[list[dict[str, Any]]] = None
    run_usage: Optional[WireUsage] = None
    schema_warnings: Optional[list[dict[str, Any]]] = None
    session_ref: Optional[str] = None
    skill_diagnostics: Optional[dict[str, Any]] = None
    structured_output: Optional[Any] = None
    terminal_cause_kind: Optional[Literal['unknown', 'hook_denied', 'hook_failure', 'llm_failure', 'tool_failure', 'structured_output_validation_failed', 'budget_exhausted', 'time_budget_exceeded', 'retry_exhausted', 'turn_limit_reached', 'runtime_apply_failure', 'fatal_failure']] = None


@dataclass
class InjectSystemContextParams:
    """Parameters for `session/inject_context`, which appends one ordinary durable
ordered System message at the admitted transcript boundary.

The injected body is the typed
[`CoreRenderable`](meerkat_core::lifecycle::run_primitive::CoreRenderable)
owner rather than a bare
`text` string: surfaces parse their inbound payload into the renderable at
the ingress boundary and the handler threads it straight through to
`AppendSystemContextRequest.content`. A plain-text client payload still
deserializes via `CoreRenderable`'s tagged `text` variant. The rendered
string is preserved exactly, including empty and whitespace-only content."""
    content: dict[str, Any]
    session_id: str
    idempotency_key: Optional[str] = None
    source: Optional[str] = None


@dataclass
class InjectSystemContextResult:
    """Result for `session/inject_context`."""
    status: Literal['applied', 'duplicate']


@dataclass
class InstructionActivationIdentity:
    """Typed identity sealed onto one durable chronological activation row."""
    activation_id: str
    origin_session_id: str
    render_version: int
    revision: dict[str, Any]
    supersedes: Optional[str] = None


@dataclass
class InstructionActivationReadPage:
    """One page of durable activation records in transcript order."""
    records: list[dict[str, Any]]
    session_id: str
    key_state: Optional[dict[str, Any]] = None
    next_offset: Optional[int] = None


@dataclass
class InstructionActivationRecord:
    """Durable transcript record for one instruction activation."""
    activation_ordinal: int
    identity: InstructionActivationIdentity
    projection_witness: dict[str, Any]
    session_id: str


@dataclass
class InstructionActivationRequest:
    """Explicit request to append one immutable instruction revision transition."""
    activation_id: str
    body: str
    expectation: dict[str, Any]
    revision: dict[str, Any]
    supersedes: Optional[str] = None


@dataclass
class InstructionActivationReceipt:
    """Reproducible receipt returned by the safe-boundary activation facade."""
    disposition: Literal['applied', 'duplicate']
    record: InstructionActivationRecord


@dataclass
class InstructionRevisionRef:
    """Immutable application-owned instruction artifact reference."""
    content_sha256: str
    key: str
    namespace: str
    revision_id: str


@dataclass
class InterruptParams:
    """Parameters for `turn/interrupt`."""
    session_id: str


# Parameters for `turn/start`.
#
# `provider_params`, `reasoning_effort` and `auth_binding` carry the
# canonical Inherit/Set/Clear
# tri-state via [`TurnMetadataOverride`]: `None` keeps the session's current
# value, `Some(Set)` overrides it, `Some(Clear)` removes it. Unknown fields
# (including the retired `clear_*` split wire form) fail closed at the serde
# boundary. This prevents cross-realm credential bleed in multi-tenant
# setups (deferral §2 / Dogma §10).
#
# `max_tokens`, `output_schema` and `structured_output_retries` are build
# settings, fixed when the session's agent is built: a runtime-routed turn
# has no carrier for them. They are refused at the serde boundary, before
# any session work; an explicit `null` keeps meaning "inherit". The fields
# stay on the type for typed callers, which
# `start_turn_with_params` refuses the same way.
class StartTurnParams(TypedDict, total=False):
    additional_instructions: NotRequired[Optional[list[str]]]
    auth_binding: NotRequired[Optional[WireAuthBindingRef | dict[str, Any]]]
    injected_context: NotRequired[Optional[list[ContentInput]]]
    keep_alive: NotRequired[Optional[bool]]
    max_tokens: NotRequired[None]
    model: NotRequired[Optional[str]]
    output_schema: NotRequired[None]
    prompt: Required[ContentInput]
    provider: NotRequired[Optional[str]]
    provider_params: NotRequired[Optional[dict[str, Any]]]
    reasoning_effort: NotRequired[Optional[Literal['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] | dict[str, Any]]]
    self_hosted_server_id: NotRequired[Optional[str]]
    session_events: NotRequired[Optional[bool]]
    session_id: Required[str]
    skill_refs: NotRequired[Optional[list[WireSkillRef]]]
    structured_output_retries: NotRequired[None]
    system_prompt: NotRequired[Optional[str]]
    transient_turn_context: NotRequired[Optional[str]]
    turn_tool_overlay: NotRequired[Optional[PublicTurnToolOverlay]]


@dataclass
class StopRunParams:
    """Parameters for `turn/stop_run`.

`run_id` is the exact run to stop. Clients learn it from the
`run_started` event (`identity.run_id`) or from an input's `last_run_id`."""
    reason: str
    run_id: str
    session_id: str


@dataclass
class StopRunResult:
    """Result for `turn/stop_run` and its REST route."""
    receipt: WireRunStopReceipt
    session_id: str


@dataclass
class WireRunStopContributor:
    """One input that contributed to a stopped run."""
    completion: WireRunStopCompletion
    input_id: str
    terminal: Optional[WireInputTerminalOutcome] = None


@dataclass
class CompactSessionParams:
    """Parameters for `session/compact`."""
    session_id: str


@dataclass
class CompactSessionResult:
    """Result for `session/compact`."""
    outcome: WireCompactionRequestOutcome
    session_id: str


@dataclass
class ListSessionTranscriptRevisionsParams:
    """Request payload for `session/transcript_revisions`."""
    session_id: str
    limit: Optional[int] = None
    offset: Optional[int] = None


@dataclass
class ListSessionsParams:
    """Parameters for `session/list` (all optional)."""
    labels: Optional[dict[str, str]] = None
    limit: Optional[int] = None
    offset: Optional[int] = None


@dataclass
class ListSessionsResult:
    """Result for `session/list`."""
    sessions: list[dict[str, Any]]


@dataclass
class ProvisionApiKeyParams:
    """Request payload for `auth/login/provision_api_key`."""
    access_token: str
    binding_id: Optional[str] = None
    profile_id: Optional[str] = None
    realm_id: Optional[str] = None


@dataclass
class ReadInstructionActivationsParams:
    """Request payload for `session/instruction_activations`."""
    session_id: str
    key: Optional[str] = None
    limit: Optional[int] = None
    namespace: Optional[str] = None
    offset: Optional[int] = None


@dataclass
class ReadSessionHistoryParams:
    """Parameters for `session/history`."""
    session_id: str
    limit: Optional[int] = None
    offset: Optional[int] = None


@dataclass
class ReadSessionParams:
    """Parameters for `session/read`."""
    session_id: str


@dataclass
class ReadSessionTranscriptRevisionParams:
    """Request payload for `session/transcript_revision`."""
    revision: str
    session_id: str
    limit: Optional[int] = None
    offset: Optional[int] = None


@dataclass
class SessionInputStateParams:
    """Parameters for `session/input_status`."""
    selector: dict[str, Any]
    session_id: str


@dataclass
class SessionInputStateSelector:
    """Typed selector for `session/input_status`: exactly one lookup key."""


@dataclass
class SessionInputStateResult:
    """Result for `session/input_status`."""
    state: Optional[dict[str, Any]] = None


@dataclass
class RecallInputParams:
    """Parameters for `session/recall_input`.

`selector` names the input exactly as `session/input_status` does: by the
runtime input id the submit answered, or by the idempotency key the caller
submitted it under."""
    selector: SessionInputStateSelector
    session_id: str


@dataclass
class RecallInputResult:
    """Result for `session/recall_input`."""
    recall: WireQueuedInputRecall
    session_id: str


@dataclass
class RealmIdParams:
    """Request payload for `auth/profile/list` and `realm/get`."""
    realm_id: str


@dataclass
class RestoreSessionTranscriptRevisionParams:
    """Request payload for `session/restore_transcript_revision`."""
    reason: TranscriptRewriteReason
    revision: str
    session_id: str
    actor: Optional[str] = None
    expected_parent_revision: Optional[str] = None
    running_behavior: Optional[Literal['reject']] = None


@dataclass
class RewriteSessionTranscriptParams:
    """Request payload for `session/rewrite_transcript`."""
    reason: TranscriptRewriteReason
    replacement: list[TranscriptRewriteMessage]
    selection: TranscriptRewriteSelection
    session_id: str
    actor: Optional[str] = None
    expected_parent_revision: Optional[str] = None
    running_behavior: Optional[Literal['reject']] = None


@dataclass
class RuntimeHostCapabilities:
    """Runtime capability surface for a host."""
    contract_version: ContractVersion
    features: RuntimeHostFeatureFlags


@dataclass
class RuntimeHostFeatureFlags:
    """Existing host capability facts exposed as typed booleans."""
    approvals: bool
    artifacts: bool
    blobs: bool
    comms: bool
    event_replay: bool
    external_members: bool
    mcp_live: bool
    mobs: bool
    runtime_backed_sessions: bool
    schedules: bool
    secure_remote_rpc: bool
    session_events: bool
    session_streams: bool
    skills: bool
    durable_jobs: Optional[bool] = None
    multi_host_mobs: Optional[bool] = None


@dataclass
class RuntimeHostHealth:
    """Runtime health projection for a host."""
    contract_version: ContractVersion
    status: Literal['ok', 'degraded', 'unhealthy']
    checks: Optional[dict[str, Literal['ok', 'degraded', 'unhealthy']]] = None


@dataclass
class RuntimeHostInfo:
    """Read-only host information. This is a projection, not a registry entry."""
    capabilities: RuntimeHostCapabilities
    contract_version: ContractVersion
    endpoints: dict[str, Any]
    health: RuntimeHostHealth
    host_id: str
    host_id_scope: Literal['process', 'realm_instance']
    process_name: str
    process_version: str
    realm: dict[str, Any]
    placement_labels: Optional[dict[str, str]] = None
    policy_profile_summary: Optional[str] = None


@dataclass
class Schedule:
    """Canonical public projection returned by every `schedule/*` RPC method. `ended`, `expires_at_utc`, `overdue`, `read_at_wake`, `condition` and `successor` are left out when they do not apply."""
    created_at_utc: str
    misfire_policy: dict[str, Any]
    missing_target_policy: Literal['skip', 'mark_misfired']
    next_occurrence_ordinal: int
    overlap_policy: Literal['allow_concurrent', 'skip_if_running']
    phase: Literal['active', 'paused', 'deleted']
    planning_horizon_days: int
    planning_horizon_occurrences: int
    revision: int
    schedule_id: str
    target: dict[str, Any]
    trigger: dict[str, Any]
    updated_at_utc: str
    commissioning_agent: Optional[PrincipalRef] = None
    deleted_at_utc: Optional[str] = None
    description: Optional[str] = None
    labels: Optional[dict[str, str]] = None
    name: Optional[str] = None
    planning_cursor_utc: Optional[str] = None
    superseded_ack_ids: Optional[list[str]] = None
    ended: Optional[dict[str, Any]] = None
    expires_at_utc: Optional[str] = None
    overdue: Optional[Literal['each', 'latest_only'] | str] = None
    read_at_wake: Optional[list[dict[str, Any]]] = None
    condition: Optional[str] = None
    successor: Optional[str] = None


@dataclass
class ScheduleToolCallParams:
    """Parameters for `schedule/call`."""
    name: str
    arguments: Optional[Any] = None


@dataclass
class ScheduleToolsResult:
    """Result for `schedule/tools`."""
    tools: list[Any]


@dataclass
class SessionForkResult:
    """Result of creating an edited transcript branch."""
    cache_inheritance: dict[str, Any]
    message_count: int
    session_id: str
    source_session_id: str
    reactivated_instruction_count: Optional[int] = None
    session_ref: Optional[str] = None


@dataclass
class SessionPeerResponseTerminalParams:
    """Dedicated request payload for `session/peer_response_terminal`.

Not `PartialEq`: `result` is opaque peer-returned bytes carried as
`Box<RawValue>` (pass-through fidelity — the peer is the typed
authority over its own payload shape). Allow-listed per
`dogma-blind-spots` §7 alongside tool-call args."""
    peer_id: PeerId
    request_id: str
    result: Any
    session_id: str
    status: Literal['completed', 'failed', 'cancelled']
    display_name: Optional[PeerName] = None


@dataclass
class SystemPromptUpdateResult:
    """Durable result of a keyed prompt update."""
    key: SystemPromptKey
    message_index: int
    session_id: str
    status: Literal['applied', 'duplicate']
    transcript_revision: str
    version: SystemPromptVersion
    commit: Optional[dict[str, Any]] = None


@dataclass
class SessionTranscriptRewriteResult:
    """Result of committing a same-session transcript rewrite."""
    commit: dict[str, Any]
    message_count: int
    parent_revision: str
    revision: str
    session_id: str


@dataclass
class UpdateSystemPromptParams:
    """Request payload for `session/update_system_prompt`.

Unlike a generic transcript rewrite, this operation can only mint the next
version of one typed prompt key. `target_message_index` is required only
for the first explicit adoption of an existing unversioned System row."""
    content: str
    key: SystemPromptKey
    session_id: str
    actor: Optional[str] = None
    expected_parent_revision: Optional[str] = None
    expected_version: Optional[SystemPromptVersion] = None
    target_message_index: Optional[int] = None


@dataclass
class WireProvisionApiKeyResult:
    """`auth/login/provision_api_key` success body."""
    auth_binding: WireAuthBindingRef
    auth_mode: str
    binding_id: str
    has_api_key: bool
    profile_id: str
    provider: str
    realm_id: str
    scopes: list[str]


@dataclass
class WireSessionTranscriptRevision:
    """Full transcript revision body in canonical wire format."""
    has_more: bool
    head_revision: str
    message_count: int
    messages: list[dict[str, Any]]
    offset: int
    revision: str
    session_id: str
    limit: Optional[int] = None
    session_ref: Optional[str] = None


@dataclass
class WireSessionTranscriptRevisionList:
    """Ordered (oldest-first) transcript revision commit list in canonical wire
format."""
    entries: list[dict[str, Any]]
    head_revision: str


@dataclass
class WireToolGrant:
    """One scoped tool grant."""
    expires_at_ms: int
    grant_id: str
    issued_at_ms: int
    issuer: WireToolGrantIssuer
    status: WireToolGrantStatus
    subject: WireToolGrantSubject
    target: WireToolGrantTarget
    ended_at_ms: Optional[int] = None
    reason: Optional[str] = None
    scope: Optional[WireToolGrantScope] = None


@dataclass
class WireUnreadableToolGrant:
    """A stored grant row the server cannot read (written by a newer version,
or damaged). It opens nothing."""
    detail: str
    grant_id: str


@dataclass
class WireToolGrantAuditRow:
    """One audit row: its place in the subject's log, when it was recorded, and
its event."""
    at_ms: int
    event: WireToolGrantAuditEvent
    sequence: int


@dataclass
class WireUnreadableToolGrantAuditRow:
    """An audit row of the page the server cannot read (written by a newer
version, or damaged): its place in the subject's log."""
    detail: str
    sequence: int


@dataclass
class WireToolGrantGateEntries:
    """The entries of a build's tool grant gate as `tool_grants/list` shows
them: built-in tool families, tool names, MCP servers and the
unconfigured-servers mode. Advisory, so tolerant: a field this version
does not know is ignored, never refused, and a newer server's gate never
fails the result it rides on. (A gate a request names is the closed
[`WireGrantGatedTools`].)"""
    families: Optional[list[str]] = None
    mcp_servers: Optional[list[str]] = None
    tools: Optional[list[str]] = None
    unconfigured_mcp_servers: Optional[bool] = None


@dataclass
class WireToolGrantGateView:
    """A build's tool grant gate: what it gates, and the role entries it
ignores as not mounted (never gated, never open)."""
    gated: Optional[WireToolGrantGateEntries] = None
    not_mounted: Optional[WireToolGrantGateEntries] = None


@dataclass
class WireMemberToolGrantGate:
    """A mob member identity's tool grant gate, as `tool_grants/list` answers
it: what its live build runs, and what its next build resolves."""
    next_build: WireToolGrantGateView
    running: Optional[WireToolGrantGateView] = None


@dataclass
class GrantToolParams:
    """`tool_grants/grant` parameters. Exactly one of `expires_at_ms` and
`duration_ms` bounds the grant, at most the host's maximum lifetime. A
`current_run` scope also ends it with the run its session is running
when it is issued."""
    subject: ToolGrantSubjectRequest
    target: ToolGrantTargetRequest
    decision_ref: Optional[str] = None
    duration_ms: Optional[int] = None
    expires_at_ms: Optional[int] = None
    reason: Optional[str] = None
    scope: Optional[ToolGrantScopeRequest] = None


@dataclass
class GrantToolResult:
    """`tool_grants/grant` result."""
    grant: WireToolGrant
    applies: Optional[WireToolGrantApplies] = None


@dataclass
class RevokeToolGrantParams:
    """`tool_grants/revoke` parameters."""
    grant_id: str
    reason: Optional[str] = None


@dataclass
class RevokeToolGrantResult:
    """`tool_grants/revoke` result. A revoke is idempotent: `changed` says
whether this revoke ended the grant."""
    changed: bool
    grant: WireToolGrant


@dataclass
class ListToolGrantsParams:
    """`tool_grants/list` parameters."""
    subject: ToolGrantSubjectRequest
    include_ended: Optional[bool] = None


@dataclass
class ListToolGrantsResult:
    """`tool_grants/list` result. Due grants are settled as expired first."""
    grants: list[WireToolGrant]
    gate: Optional[WireMemberToolGrantGate] = None
    unreadable: Optional[list[WireUnreadableToolGrant]] = None


@dataclass
class ToolGrantAuditParams:
    """`tool_grants/audit` parameters: a page of the subject's audit log."""
    subject: ToolGrantSubjectRequest
    after_sequence: Optional[int] = None
    limit: Optional[int] = None


@dataclass
class ToolGrantAuditResult:
    """`tool_grants/audit` result. `next_sequence` is the `after_sequence` of
the next page while more rows may follow."""
    rows: list[WireToolGrantAuditRow]
    next_sequence: Optional[int] = None
    unreadable: Optional[list[WireUnreadableToolGrantAuditRow]] = None


@dataclass
class InstructionSetErrorData:
    """The `data` of a JSON-RPC error that refuses an operator-instruction write
or read: its code in the closed refusal vocabulary."""
    instruction_set_code: InstructionSetErrorCode


@dataclass
class WireInstructionSlotView:
    """A slot's revision and effect."""
    effect: InstructionEffect
    revision: int


@dataclass
class WireInstructionEffectiveSlot:
    """The committed entry that put a slot's state in effect in a session."""
    effect: InstructionEffect
    entry_sequence: int
    kind: InstructionEntryKind
    message_index: int
    revision: int
    run_id: Optional[RunId] = None


@dataclass
class WireSessionInstructionSlot:
    """One slot of a session: its recorded target and the entry in effect."""
    key: str
    namespace: str
    state: WireInstructionSlotState
    effective: Optional[WireInstructionEffectiveSlot] = None
    recorded: Optional[WireInstructionSlotView] = None


@dataclass
class SetSessionInstructionParams:
    """Request payload for `session/set_instruction`: one session-owned write of
a slot's body at a revision."""
    body: str
    key: str
    namespace: str
    revision: int
    session_id: str
    content_sha256: Optional[str] = None


@dataclass
class RevokeSessionInstructionParams:
    """Request payload for `session/revoke_instruction`: revoke one session-owned
slot at a higher revision."""
    key: str
    namespace: str
    revision: int
    session_id: str


@dataclass
class SessionInstructionStatusParams:
    """Request payload for `session/instruction_status`."""
    session_id: str


@dataclass
class SessionInstructionWriteResult:
    """Response payload for `session/set_instruction` and
`session/revoke_instruction`, returned once the target is durable in the
session document. The change applies at the session's next fresh run
start."""
    disposition: WireSessionInstructionDisposition
    key: str
    namespace: str
    revision: int
    session_id: str
    target_generation: int


@dataclass
class SessionInstructionStatusResult:
    """Response payload for `session/instruction_status`: the session's
committed operator-instruction state, read without materializing it."""
    entry_sequence: int
    owner: WireInstructionTargetOwner
    session_id: str
    slots: list[WireSessionInstructionSlot]
    target_generation: int
    lowering: Optional[WireInstructionLowering] = None


@dataclass
class WireInstructionRecord:
    """One desired record of a mob."""
    effect: InstructionEffect
    key: str
    namespace: str
    revision: int
    target: WireInstructionTarget
    body_bytes: Optional[int] = None
    content_sha256: Optional[str] = None


@dataclass
class WireMemberInstructionSlot:
    """One slot of one mob member."""
    desired: WireInstructionSlotView
    key: str
    namespace: str
    state: WireInstructionSlotState
    effective: Optional[WireInstructionEffectiveSlot] = None
    recorded: Optional[WireInstructionSlotView] = None


@dataclass
class WireMemberInstructionDelivery:
    """A member's delivery facts."""
    state: WireMemberInstructionDeliveryState
    recorded_generation: Optional[int] = None


@dataclass
class WireMemberInstructionStatus:
    """One member's operator-instruction status."""
    agent_identity: str
    delivery: WireMemberInstructionDelivery
    effective_read: WireInstructionEffectiveRead
    live_channel_open: bool
    profile: str
    residency: WireInstructionResidency
    slots: list[WireMemberInstructionSlot]


@dataclass
class MobSetInstructionParams:
    """Request payload for `mob/set_instruction`: one slot's body at a revision,
for the members the target selects."""
    body: str
    key: str
    mob_id: str
    namespace: str
    revision: int
    target: WireInstructionTarget
    content_sha256: Optional[str] = None


@dataclass
class MobRevokeInstructionParams:
    """Request payload for `mob/revoke_instruction`: revoke one slot at a higher
revision. The record keeps its target."""
    key: str
    mob_id: str
    namespace: str
    revision: int


@dataclass
class MobInstructionStatusParams:
    """Request payload for `mob/instruction_status`: the mob's records
(optionally one namespace or slot) and one page of members (optionally
one member or one profile)."""
    mob_id: str
    agent_identity: Optional[str] = None
    key: Optional[str] = None
    limit: Optional[int] = None
    namespace: Optional[str] = None
    offset: Optional[int] = None
    profile: Optional[str] = None


@dataclass
class MobInstructionWriteResult:
    """Response payload for `mob/set_instruction` and `mob/revoke_instruction`,
returned once the committed record is durable in the mob's journal.
Delivery to the members is asynchronous: `mob/instruction_status` reports
it."""
    disposition: WireMobInstructionDisposition
    generation: int
    key: str
    matched_members: int
    mob_id: str
    namespace: str
    revision: int


@dataclass
class MobInstructionStatusResult:
    """Response payload for `mob/instruction_status`. Reads the committed session
documents and never wakes or materializes a member."""
    desired: list[WireInstructionRecord]
    generation: int
    members: list[WireMemberInstructionStatus]
    mob_id: str
    next_offset: Optional[int] = None


@dataclass
class WireNoActionRecord:
    """The record a session keeps of a run that ended by declaring no action:
which run, and the reason its agent declared. It is answered while that
run is the last thing the session holds.

A later server may add members; a reader ignores a member it does not
know."""
    reason: str
    run_id: str


@dataclass
class SessionNoActionRecordParams:
    """Request payload for `session/no_action_record`."""
    session_id: str
    run_id: Optional[str] = None


@dataclass
class SessionNoActionRecordResult:
    """Response payload for `session/no_action_record`."""
    record: Optional[WireNoActionRecord] = None


@dataclass
class WireSessionGuidance:
    """One guidance of a session: the version and digest its status speaks of,
and the status."""
    content_sha256: str
    guidance: str
    status: WireGuidanceStatus
    version: int
    reason: Optional[WireGuidanceReason] = None
    road: Optional[WireGuidanceRoad] = None


@dataclass
class SessionGuidanceStatusParams:
    """Request payload for `session/guidance_status`."""
    session_id: str


@dataclass
class SessionGuidanceStatusResult:
    """Response payload for `session/guidance_status`: the session's committed
guidance state, read without materializing it. One record per guidance a
build of the session observed, sorted by guidance name; empty for a
session no build matched a guidance to."""
    guidance: list[WireSessionGuidance]
    session_id: str


@dataclass
class WireCanonicalPart:
    """One canonical part of a rendering: consecutive byte ranges on character
boundaries of at most the presenter's part size, each with its own
digest."""
    count: int
    index: int
    part_digest: str


@dataclass
class WirePresentationLink:
    """The link a summary presentation carried to the full presentation of a
decision's rendering, and the digest of the rendering that link served
when it was followed. A surface with a size limit shows a summary that
says it is shortened, with such a link; the summary counts as a complete
presentation only when the link served the held rendering."""
    reference: str
    served_digest: str


@dataclass
class WirePresentationRecord:
    """One recorded presentation of a decision's rendering."""
    at_ms: int
    audience: WirePresentationAudience
    channel_ref: str
    message_ref: str
    parts_shown: list[WireCanonicalPart]
    subject_digest: str
    link: Optional[WirePresentationLink] = None
    max_part_bytes: Optional[int] = None


@dataclass
class WireDecisionOutcome:
    """A decided decision's outcome: who decided, and the evidence."""
    evidence: WireDecisionEvidence
    tier: WireDecisionTier


@dataclass
class WireDecisionEffect:
    """What an executed decision did, as its kind names it: each field names
one thing its execution committed. An executed `grant.child` decision
names the grant it issued. Read tolerantly: a field this version does
not know is ignored."""
    grant_id: Optional[str] = None


@dataclass
class WireDecision:
    """One durable decision, as its row stands at the read."""
    approver_id: str
    created_at_ms: int
    deadline_at_ms: int
    decision_id: str
    kind: str
    notice: WireDecisionNoticeState
    operation_id: str
    permit_issued: bool
    phase: WireDecisionPhase
    renderer: str
    request_digest: str
    requester: str
    revision: int
    stage: WireDecisionStage
    subject_digest: str
    subject_key: str
    decided_at_ms: Optional[int] = None
    effect: Optional[WireDecisionEffect] = None
    ended_at_ms: Optional[int] = None
    execution_refusal: Optional[str] = None
    first_presented_to_approver_at_ms: Optional[int] = None
    outcome: Optional[WireDecisionOutcome] = None
    presentations: Optional[list[WirePresentationRecord]] = None
    request: Optional[Any] = None
    reviewer: Optional[str] = None


@dataclass
class WireUnreadableDecision:
    """A stored decision row the server cannot read (written by a newer
version, or torn). Nothing executes it."""
    decision_id: str
    detail: str


@dataclass
class DecisionPresentationRequest:
    """What a host presenter showed. Closed."""
    at_ms: int
    audience: DecisionAudienceRequest
    channel_ref: str
    message_ref: str
    parts_shown: list[WireCanonicalPart]
    subject_digest: str
    link: Optional[WirePresentationLink] = None
    max_part_bytes: Optional[int] = None


@dataclass
class DecisionListParams:
    """`decision/list` parameters: every field set must match. The page holds
at most `limit` decisions (100 when absent, at most 500), in decision id
order after `after`."""
    after: Optional[str] = None
    approver_id: Optional[str] = None
    kind: Optional[str] = None
    limit: Optional[int] = None
    phase: Optional[WireDecisionPhase] = None
    requester: Optional[str] = None


@dataclass
class DecisionListResult:
    """`decision/list` result. Each decision is read at the server's clock: one
past its deadline reads as expired."""
    decisions: list[WireDecision]
    next_after: Optional[str] = None
    unreadable: Optional[list[WireUnreadableDecision]] = None


@dataclass
class DecisionGetParams:
    """`decision/get` parameters."""
    decision_id: str
    include_request: Optional[bool] = None


@dataclass
class DecisionResult:
    """The result of `decision/get`, `decision/present`, `decision/withdraw`
and `decision/decide`: the decision as it stands after the call."""
    decision: WireDecision


@dataclass
class DecisionRenderingParams:
    """`decision/rendering` parameters. `max_part_bytes` splits the rendering
into canonical parts of at most that many bytes; absent, it is one part."""
    decision_id: str
    max_part_bytes: Optional[int] = None


@dataclass
class DecisionRenderingResult:
    """`decision/rendering` result: the one canonical rendering of the held
request and its canonical parts for the asked part size."""
    decision_id: str
    parts: list[WireCanonicalPart]
    renderer: str
    rendering: str
    subject_digest: str
    max_part_bytes: Optional[int] = None


@dataclass
class DecisionPresentParams:
    """`decision/present` parameters: record what a host presenter showed. It
counts only when it shows every canonical part of the held rendering, or
is a summary whose link served the held rendering, to the party that
decides now."""
    decision_id: str
    presentation: DecisionPresentationRequest


@dataclass
class DecisionWithdrawParams:
    """`decision/withdraw` parameters: the connection withdraws as the host."""
    decision_id: str


@dataclass
class WireDecisionNoticePresentation:
    """The rendering a `presented` notice showed: the decision's whole
rendering, its renderer and digest, and its canonical parts (one part:
the whole rendering)."""
    parts: list[WireCanonicalPart]
    renderer: str
    rendering: str
    subject_digest: str


@dataclass
class WireDecisionNotice:
    """`decision/notice` parameters: what an `rkat-rpc` stdio connection showed
its operator about one durable decision. The connection presents each
open decision addressed to an approver id its operator acts for that it
has not presented yet: when the decision opens while the connection is
open, and when its client lists (`decision/list`) a page that holds it.
It writes a `presented` notice carrying the whole rendering, then records
that presentation (to the approver, with this notice's id as its message
reference); a listed page's notices precede the list's answer. A notice
grants nothing: the operator decides with `decision/decide` on the same
connection."""
    approver_id: str
    decision_id: str
    event: WireDecisionNoticeEvent
    kind: str
    notice_id: str
    phase: WireDecisionPhase
    requester: str
    presentation: Optional[WireDecisionNoticePresentation] = None


@dataclass
class RequestToolGrantParams:
    """`tool_grants/request` parameters: ask for a grant a person approves
through a durable decision of kind `tool_grant.issue`. `duration_ms`
bounds the grant from its issuance, at most the host's maximum lifetime;
a `current_run` scope also scopes it to the run its session is running
when it is asked. Closed, as `tool_grants/grant`'s parameters: a request
names no approver (the host's policy does)."""
    duration_ms: int
    subject: ToolGrantSubjectRequest
    target: ToolGrantTargetRequest
    reason: Optional[str] = None
    scope: Optional[ToolGrantScopeRequest] = None


@dataclass
class RequestToolGrantResult:
    """`tool_grants/request` result: the request as a list shows it (status
`requested`, the id its grant gets when it is issued, the approval as its
issuer) and the decision that holds it."""
    decision: WireDecision
    grant: WireToolGrant


# Private host/gateway execution declaration for a callback tool.
class CallbackToolExecutionFast(TypedDict, total=False):
    mode: Required[Literal['fast']]

class CallbackToolExecutionDetached(TypedDict, total=False):
    credential_scopes: NotRequired[list[str]]
    idempotency_scope: Required[JobIdempotencyScope]
    mode: Required[Literal['detached']]
    restart_class: Required[JobRestartClass]
    runner: Required[JobRunner]
    submission_timeout_ms: Required[int]

CallbackToolExecution = CallbackToolExecutionFast | CallbackToolExecutionDetached

# Durable job wire type for JobDeliveryKind.
class JobDeliveryKindRecord(TypedDict, total=False):
    kind: Required[Literal['record']]

class JobDeliveryKindNotification(TypedDict, total=False):
    kind: Required[Literal['notification']]

class JobDeliveryKindEvent(TypedDict, total=False):
    handling_mode: Required[WireHandlingMode]
    kind: Required[Literal['event']]

JobDeliveryKind = JobDeliveryKindRecord | JobDeliveryKindNotification | JobDeliveryKindEvent

# Whether the census behind a [`JobHealthSummary`] read every row it needed.
#
# `complete` means every candidate row was read and the phase counts are
# exact. `truncated` means the scan window filled at `scanned` rows out of an
# unknown larger population: the phase counts are a lower bound over the rows
# that were read, and `status` is `unreadable`.
class JobHealthCoverageComplete(TypedDict, total=False):
    kind: Required[Literal['complete']]

class JobHealthCoverageTruncated(TypedDict, total=False):
    kind: Required[Literal['truncated']]
    limit: Required[int]
    scanned: Required[int]

JobHealthCoverage = JobHealthCoverageComplete | JobHealthCoverageTruncated

# Rung of a job-health census.
#
# `unreadable` is not a rung between `ok` and `degraded`: it says the census
# did not establish anything, because a read failed or the scan stopped at
# its window. It is distinct from `degraded` on purpose - `degraded` asserts
# that some job is wedged, and a scan that never reached the rows observed no
# such thing, so an operator paging on `degraded` can trust that something
# was actually seen.
JobHealthStatus = Literal['ok', 'degraded', 'unreadable']

# Durable job wire type for JobIdempotencyScope.
JobIdempotencyScope = Literal['tool_call', 'interaction_and_arguments', 'host_semantic_key']

# Durable job wire type for JobPhase.
JobPhase = Literal['unsubmitted', 'queued', 'claimed', 'running', 'waiting_external', 'loss_observed', 'retry_scheduled', 'succeeded', 'failed', 'cancelled', 'worker_lost', 'needs_attention']

# Durable job wire type for JobRestartClass.
JobRestartClass = Literal['adoptable', 'checkpoint_resumable', 'replayable', 'non_resumable']

# Durable job wire type for JobTerminalResult.
class JobTerminalResultSucceeded(TypedDict, total=False):
    kind: Required[Literal['succeeded']]
    result_ref: NotRequired[Optional[str]]

class JobTerminalResultFailed(TypedDict, total=False):
    code: Required[str]
    detail_ref: NotRequired[Optional[str]]
    kind: Required[Literal['failed']]

class JobTerminalResultCancelled(TypedDict, total=False):
    kind: Required[Literal['cancelled']]

class JobTerminalResultWorkerLost(TypedDict, total=False):
    kind: Required[Literal['worker_lost']]

class JobTerminalResultNeedsAttention(TypedDict, total=False):
    kind: Required[Literal['needs_attention']]
    reason: Required[str]

JobTerminalResult = JobTerminalResultSucceeded | JobTerminalResultFailed | JobTerminalResultCancelled | JobTerminalResultWorkerLost | JobTerminalResultNeedsAttention

# Durable job wire type for MonitorOutputProtocol.
MonitorOutputProtocol = Literal['framed_jsonl', 'lines']

# Public handling mode for mob member delivery.
WireHandlingMode = Literal['queue', 'steer']

@dataclass
class JobArtifactRef:
    """Wire payload for JobArtifactRef."""
    reference: str


@dataclass
class JobAttemptAuthority:
    """Host-only write authority. This type must never be embedded in app job
summaries or ordinary status responses."""
    attempt_id: str
    fence: int
    job_id: str


@dataclass
class JobHealthSummary:
    """Wire payload for JobHealthSummary."""
    awaiting_members: int
    coverage: JobHealthCoverage
    needs_attention: int
    pending_outbox_jobs: int
    queued: int
    running: int
    runtime_inbox_backlog: int
    stale_leases: int
    status: JobHealthStatus


@dataclass
class JobProgress:
    """Wire payload for JobProgress."""
    cursor: int
    detail: str


@dataclass
class JobRunner:
    """Request payload for JobRunner."""
    name: str
    version: str


@dataclass
class JobSummary:
    """Safe application-facing job projection."""
    attempt_count: int
    cancel_requested: bool
    delivery_backlog: int
    job_id: str
    phase: JobPhase
    restart_class: JobRestartClass
    runner: JobRunner
    subscription_count: int
    progress: Optional[JobProgress] = None
    terminal_result: Optional[JobTerminalResult] = None


@dataclass
class JobsArtifactsParams:
    """Wire payload for JobsArtifactsParams."""
    job_id: str


@dataclass
class JobsArtifactsResult:
    """Wire payload for JobsArtifactsResult."""
    artifacts: list[JobArtifactRef]
    job_id: str


@dataclass
class JobsCancelParams:
    """Wire payload for JobsCancelParams."""
    job_id: str


@dataclass
class JobsCancelResult:
    """Wire payload for JobsCancelResult."""
    job: JobSummary


@dataclass
class JobsGetParams:
    """Wire payload for JobsGetParams."""
    job_id: str


@dataclass
class JobsGetResult:
    """Wire payload for JobsGetResult."""
    job: JobSummary


@dataclass
class JobsHealthResult:
    """Wire payload for JobsHealthResult."""
    detached_jobs: JobHealthSummary


@dataclass
class JobsListParams:
    """Wire payload for JobsListParams."""
    limit: Optional[int] = None
    session_id: Optional[str] = None


@dataclass
class JobsListResult:
    """Wire payload for JobsListResult."""
    jobs: list[JobSummary]


@dataclass
class JobsProgressParams:
    """Wire payload for JobsProgressParams."""
    job_id: str


@dataclass
class JobsProgressResult:
    """Wire payload for JobsProgressResult."""
    job_id: str
    phase: JobPhase
    progress: Optional[JobProgress] = None


@dataclass
class JobsResultParams:
    """Wire payload for JobsResultParams."""
    job_id: str


@dataclass
class JobsResultResult:
    """Wire payload for JobsResultResult."""
    job_id: str
    phase: JobPhase
    result: Optional[JobTerminalResult] = None


@dataclass
class JobsRetryParams:
    """Wire payload for JobsRetryParams."""
    job_id: str
    retry_due_at_ms: int


@dataclass
class JobsRetryResult:
    """Wire payload for JobsRetryResult."""
    job: JobSummary


@dataclass
class JobsSubscribeParams:
    """Wire payload for JobsSubscribeParams."""
    delivery: JobDeliveryKind
    job_id: str
    session_id: str
    subscription_id: str


@dataclass
class JobsSubscribeResult:
    """Wire payload for JobsSubscribeResult."""
    job: JobSummary


@dataclass
class JobsUnsubscribeParams:
    """Wire payload for JobsUnsubscribeParams."""
    job_id: str
    subscription_id: str


@dataclass
class JobsUnsubscribeResult:
    """Wire payload for JobsUnsubscribeResult."""
    job: JobSummary


@dataclass
class MetaJobCancelAckParams:
    """Wire payload for MetaJobCancelAckParams."""
    acknowledged_at_ms: int
    authority: JobAttemptAuthority


@dataclass
class MetaJobCheckpointParams:
    """Wire payload for MetaJobCheckpointParams."""
    authority: JobAttemptAuthority
    checkpoint_ref: str
    observed_at_ms: int


@dataclass
class MetaJobCompleteParams:
    """Wire payload for MetaJobCompleteParams."""
    authority: JobAttemptAuthority
    completed_at_ms: int
    result_ref: Optional[str] = None


@dataclass
class MetaJobFailParams:
    """Wire payload for MetaJobFailParams."""
    authority: JobAttemptAuthority
    code: str
    failed_at_ms: int
    detail_ref: Optional[str] = None


@dataclass
class MetaJobHeartbeatParams:
    """Wire payload for MetaJobHeartbeatParams."""
    authority: JobAttemptAuthority
    heartbeat_at_ms: int
    lease_expires_at_ms: int


@dataclass
class MetaJobMutationResult:
    """Wire payload for MetaJobMutationResult."""
    job: JobSummary


@dataclass
class MetaJobProgressParams:
    """Wire payload for MetaJobProgressParams."""
    authority: JobAttemptAuthority
    cursor: int
    detail: str
    observed_at_ms: int


@dataclass
class MonitorsStartParams:
    """Wire payload for MonitorsStartParams."""
    command: str
    delivery: JobDeliveryKind
    restart_class: JobRestartClass
    session_id: str
    submission_key: str
    timeout_secs: int
    max_line_bytes: Optional[int] = None
    max_notifications_per_window: Optional[int] = None
    max_retained_diagnostic_bytes: Optional[int] = None
    notification_window_ms: Optional[int] = None
    protocol: Optional[MonitorOutputProtocol] = None
    working_dir: Optional[str] = None


@dataclass
class MonitorsStartResult:
    """Wire payload for MonitorsStartResult."""
    job: JobSummary


@dataclass
class MobWireParams:
    """Request payload for `mob/wire`."""
    member: str
    mob_id: str
    peer: dict[str, str] | dict[str, WireTrustedPeerSpec]


@dataclass
class MobUnwireParams:
    """Request payload for `mob/unwire`."""
    member: str
    mob_id: str
    peer: dict[str, str] | dict[str, WireTrustedPeerSpec]


@dataclass
class MobIdParams:
    """Shared request payload for mob methods that address a mob by id."""
    mob_id: str


@dataclass
class MobMemberParams:
    """Shared request payload for mob methods that address one member by identity."""
    agent_identity: str
    mob_id: str


@dataclass
class MobCreateParams:
    """Request payload for `mob/create`."""
    definition: MobDefinitionInput


@dataclass
class MobCreateResult:
    """Response payload for `mob/create`."""
    claim_token: str = field(repr=False)
    mob_id: str


@dataclass
class WireQuarantinedMob:
    """One quarantined persisted mob on `mob/list`: its store did not restore
and is kept exactly as found, with no actor. A lookup of its id answers
the `mob_quarantined` refusal this row carries (`message`, `code`,
`structured_data`); `mob/restore_retry` re-attempts its restore."""
    class_: WireMobQuarantineClass
    message: str
    mob_id: str
    retryable: bool
    attempts: Optional[int] = None
    code: Optional[Literal['SESSION_NOT_FOUND', 'SCHEDULE_NOT_FOUND', 'SESSION_BUSY', 'SESSION_NOT_RUNNING', 'REQUEST_CANCELLED', 'PROVIDER_ERROR', 'BUDGET_EXHAUSTED', 'HOOK_DENIED', 'AGENT_ERROR', 'CAPABILITY_UNAVAILABLE', 'SKILL_NOT_FOUND', 'SKILL_RESOLUTION_FAILED', 'INVALID_PARAMS', 'INTERNAL_ERROR', 'DUPLICATE_INPUT', 'SUPERVISOR_ROTATION_INCOMPLETE'] | Literal['SCOPE_DENIED'] | Literal['HOST_UNAVAILABLE'] | Literal['STALE_CURSOR'] | Literal['STALE_FENCE'] | Literal['MEMBER_RELOAD_REQUIRED'] | Literal['INPUT_REFUSED'] | Literal['INPUT_NOT_READY'] | Literal['SESSION_RUNTIME_UNAVAILABLE'] | Literal['APPROVAL_STORE_UNAVAILABLE'] | Literal['APPROVAL_CONFLICT'] | Literal['APPROVAL_COMMIT_UNKNOWN'] | Literal['STALE_DELIVERY_SCOPE'] | Literal['FORK_INSTRUCTION_REFUSED'] | Literal['ADMISSION_IN_PROGRESS'] | Literal['ADMISSION_FENCE_UNAVAILABLE']] = None
    retrying: Optional[bool] = None
    structured_data: Optional[Any] = None


@dataclass
class MobListResult:
    """Response payload for `mob/list`."""
    mobs: list[dict[str, Any]]
    quarantined: Optional[list[WireQuarantinedMob]] = None


@dataclass
class WireMobLifecycleFailure:
    """Why a mob's actor has stopped, on a `mob/list` row: the fields a failed
`mob/spawn_many` row carries."""
    cause: MobSpawnManyFailureCause
    message: str
    code: Optional[Literal['SESSION_NOT_FOUND', 'SCHEDULE_NOT_FOUND', 'SESSION_BUSY', 'SESSION_NOT_RUNNING', 'REQUEST_CANCELLED', 'PROVIDER_ERROR', 'BUDGET_EXHAUSTED', 'HOOK_DENIED', 'AGENT_ERROR', 'CAPABILITY_UNAVAILABLE', 'SKILL_NOT_FOUND', 'SKILL_RESOLUTION_FAILED', 'INVALID_PARAMS', 'INTERNAL_ERROR', 'DUPLICATE_INPUT', 'SUPERVISOR_ROTATION_INCOMPLETE'] | Literal['SCOPE_DENIED'] | Literal['HOST_UNAVAILABLE'] | Literal['STALE_CURSOR'] | Literal['STALE_FENCE'] | Literal['MEMBER_RELOAD_REQUIRED'] | Literal['INPUT_REFUSED'] | Literal['INPUT_NOT_READY'] | Literal['SESSION_RUNTIME_UNAVAILABLE'] | Literal['APPROVAL_STORE_UNAVAILABLE'] | Literal['APPROVAL_CONFLICT'] | Literal['APPROVAL_COMMIT_UNKNOWN'] | Literal['STALE_DELIVERY_SCOPE'] | Literal['FORK_INSTRUCTION_REFUSED'] | Literal['ADMISSION_IN_PROGRESS'] | Literal['ADMISSION_FENCE_UNAVAILABLE']] = None
    structured_data: Optional[Any] = None


@dataclass
class MobStatusResult:
    """One active mob row returned by `mob/list`.

`failure` present means the mob's actor has stopped; `status` is the last
machine phase. The actor admits no command until a restart recovers the
mob from its durable state."""
    mob_id: str
    status: Literal['Creating', 'Running', 'Stopped', 'Completed', 'Destroyed']
    failure: Optional[WireMobLifecycleFailure] = None


@dataclass
class MobLifecycleParams:
    """Request payload for `mob/lifecycle`."""
    action: Literal['stop', 'resume', 'complete', 'reset', 'destroy']
    mob_id: str


@dataclass
class WireMobDestroyMemberRefusal:
    """A member whose durability reload the runtime refused during a destroy."""
    member: str
    refusal: WireMemberReloadRefusal


@dataclass
class WireMobDestroyReport:
    """Wire form of a mob destroy's report (`meerkat_mob::MobDestroyReport`),
field for field: a destroy result, a lifecycle destroy and the
`mob_destroy_incomplete` error data carry it. Members are their identity
strings. Empty lists are left out, and a missing flag reads as `false`."""
    errors: Optional[list[str]] = None
    events_cleared: Optional[bool] = None
    force_destroyed_members: Optional[list[str]] = None
    member_reload_refusals: Optional[list[WireMobDestroyMemberRefusal]] = None
    metadata_scrubbed: Optional[bool] = None
    namespace_cleaned: Optional[bool] = None
    orphaned_remote_members: Optional[list[str]] = None
    reloaded_members: Optional[list[str]] = None
    remote_cleanup_deadline_exceeded: Optional[bool] = None


@dataclass
class WireMobDestroyIncompleteData:
    """The `data` of a `mob_destroy_incomplete` error: the destroy did not
finish, its report says what is left, and it can be retried."""
    code: str
    destroy_report: WireMobDestroyReport
    retryable: bool


@dataclass
class MobLifecycleResult:
    """Response payload for `mob/lifecycle`."""
    action: Literal['stop', 'resume', 'complete', 'reset', 'destroy']
    mob_id: str
    ok: bool
    destroy_report: Optional[WireMobDestroyReport] = None
    stop_report: Optional[Any] = None


@dataclass
class MobSpawnParams:
    """Request payload for `mob/spawn`."""
    agent_identity: str
    mob_id: str
    profile: str
    additional_instructions: Optional[list[str]] = None
    auth_binding: Optional[WireAuthBindingRef] = None
    auto_wire_parent: Optional[bool] = None
    backend: Optional[WireMobBackendKind] = None
    binding: Optional[WireRuntimeBinding] = None
    context: Optional[Any] = None
    inherited_tool_filter: Optional[WireToolFilter] = None
    initial_message: Optional[WireContentInput] = None
    kickoff_notices: Optional[WireMobKickoffNotices] = None
    labels: Optional[dict[str, str]] = None
    launch_mode: Optional[WireMemberLaunchMode] = None
    model_override: Optional[str] = None
    override_profile: Optional[WireMobProfile] = None
    placement: Optional[str] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None
    shell_env: Optional[dict[str, str]] = None
    tool_access_policy: Optional[WireToolAccessPolicy] = None


@dataclass
class MobSpawnResult:
    """Response payload for `mob/spawn`."""
    agent_identity: str
    member_ref: WireMemberRef
    mob_id: str


@dataclass
class MobSpawnSpecParams:
    """Per-member request payload inside `mob/spawn_many`."""
    agent_identity: str
    profile: str
    additional_instructions: Optional[list[str]] = None
    auth_binding: Optional[WireAuthBindingRef] = None
    backend: Optional[WireMobBackendKind] = None
    context: Optional[Any] = None
    initial_message: Optional[WireContentInput] = None
    kickoff_notices: Optional[WireMobKickoffNotices] = None
    labels: Optional[dict[str, str]] = None
    model_override: Optional[str] = None
    placement: Optional[WireHostRef] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None


@dataclass
class MobSpawnManyParams:
    """Request payload for `mob/spawn_many`."""
    mob_id: str
    specs: list[MobSpawnSpecParams]


@dataclass
class MobSpawnManyResult:
    """Response payload for `mob/spawn_many`."""
    results: list[MobSpawnManyResultEntry]


@dataclass
class MobSpawnManyResultEntry:
    """One typed result entry in a `mob/spawn_many` response."""
    result: MobSpawnManyResultPayload
    status: MobSpawnManyResultStatus


@dataclass
class MobSpawnManySpawnedResult:
    """Successful per-member `mob/spawn_many` result payload."""
    agent_identity: str
    member_ref: WireMemberRef


@dataclass
class MobSpawnManyFailedResult:
    """Failed per-member `mob/spawn_many` result payload."""
    cause: MobSpawnManyFailureCause
    message: str
    code: Optional[Any] = None
    structured_data: Optional[Any] = None


@dataclass
class MobSpawnReceiptWire:
    """Identity-native payload for `EnsureMemberOutcome::Spawned`."""
    agent_identity: str
    member_ref: WireMemberRef


@dataclass
class MobMemberListEntryWire:
    """Public roster entry returned by `mob/ensure_member`'s `Existed` outcome
(and other surfaces that want a typed snapshot of a single member). Mirrors
the public-facing fields of `meerkat_mob::runtime::MobMemberListEntry`
without leaking bridge-internal fields."""
    agent_identity: str
    is_final: bool
    member_ref: WireMemberRef
    role: str
    runtime_mode: WireMobRuntimeMode
    status: WireMobMemberStatus
    error: Optional[str] = None
    labels: Optional[dict[str, str]] = None
    wired_to: Optional[list[str]] = None


@dataclass
class WireMemberProgressSnapshot:
    """Wire payload for WireMemberProgressSnapshot."""
    health: Literal['healthy', 'degraded', 'wedged', 'unknown']
    in_flight_work: int
    last_progress_at_ms: int
    last_progress_event: Literal['execution_advanced', 'became_idle', 'unchanged']
    run_state: Literal['idle', 'run_open', 'unknown']


@dataclass
class WireMemberCustodyDeferral:
    """A member's custody restore a mob start deferred, as its status shows it.
Advisory: its vocabularies may grow, and a reader surfaces a value it does
not know instead of refusing it."""
    cause: WireMemberCustodyDeferralCause
    restore: WireMemberCustodyRestore


@dataclass
class WireGrantGatedTools:
    """A scoped tool grant gate: the built-in tool families, the tool names and
the MCP servers a build mounts hidden and refuses at dispatch until a live
grant opens them. A session's build takes it on `session/create`
(`grant_gated_tools`); a mob profile declares its members'
(`tools.grant_gated`). A field this version does not know is refused,
never ignored."""
    families: Optional[list[str]] = None
    mcp_servers: Optional[list[str]] = None
    tools: Optional[list[str]] = None
    unconfigured_mcp_servers: Optional[bool] = None


@dataclass
class WireMobToolConfig:
    """Tool configuration embedded in a wire mob profile override."""
    builtins: Optional[bool] = None
    comms: Optional[bool] = None
    deny: Optional[list[str]] = None
    grant_gated: Optional[WireGrantGatedTools] = None
    image_generation: Optional[bool] = None
    mcp: Optional[list[str]] = None
    memory: Optional[bool] = None
    mob: Optional[bool] = None
    placed_work_orders: Optional[bool] = None
    read_only: Optional[bool] = None
    schedule: Optional[bool] = None
    shell: Optional[bool] = None
    web_search: Optional[bool] = None
    workgraph: Optional[bool] = None


@dataclass
class WireMobProfile:
    """Profile override for `mob/spawn`."""
    model: str
    auto_compact_threshold: Optional[int] = None
    backend: Optional[WireMobBackendKind] = None
    durable: Optional[bool] = None
    external_addressable: Optional[bool] = None
    image_generation_provider: Optional[Provider] = None
    max_inline_peer_notifications: Optional[int] = None
    model_fallback: Optional[ModelFallbackConfig] = None
    output_schema: Optional[Any] = None
    peer_description: Optional[str] = None
    provider: Optional[Provider] = None
    provider_params: Optional[WireProviderParamsOverride] = None
    resume_overrides: Optional[list[WireMobResumeOverrideField]] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None
    self_hosted_server_id: Optional[str] = None
    skills: Optional[list[str]] = None
    tools: Optional[WireMobToolConfig] = None


@dataclass
class WireMobRun:
    """Typed public projection of a single flow run for `mob/flow_status`.

The canonical identity and lifecycle fields (`run_id`, `mob_id`, `flow_id`,
`status`) are typed; the remaining kernel-owned step/loop projection rides
along as the `kernel` map. Producers project a domain `MobRun` into this
shape so consumers never re-derive run identity or lifecycle from a free
`serde_json::Value`."""
    flow_id: str
    mob_id: str
    run_id: str
    status: WireMobRunStatus


@dataclass
class WireMobRunMemberAccounting:
    """Per-member token accounting and the session pointer an auditor exports."""
    agent_identity: str
    role: str
    message_count: Optional[int] = None
    model: Optional[str] = None
    provider: Optional[Provider] = None
    session_id: Optional[str] = None
    usage: Optional[WireUsage] = None
    usage_unavailable: Optional[str] = None


@dataclass
class WireMobRunAccounting:
    """Token accounting projection attached to a mob run envelope.

This is deliberately NOT a second transcript authority. Full messages,
tool calls, tool results, and per-turn usage live in the session event
stream and are exported by `rkat session export-atif <session_id>` (or the
`--export-atif` flag on a run); `member_session_ids` is the pointer set for
that export. What rides here is only what is cheap and canonical at the
point a run terminalizes: the per-member session usage totals and their
attribution.

Cost is structurally absent: the model catalog carries no price data, so
no truthful monetary number can be produced in-tree. `unpriced_reason`
states that instead of emitting a zero or a guess."""
    attribution: WireMobRunUsageAttribution
    unpriced_reason: str
    usage_total: WireUsage
    member_session_ids: Optional[list[str]] = None
    members: Optional[list[WireMobRunMemberAccounting]] = None
    members_usage_unavailable: Optional[int] = None


@dataclass
class WireMobRunResultEnvelope:
    """Typed output envelope for a completed or in-flight mob flow run."""
    flow_id: str
    mob_id: str
    run_id: str
    status: WireMobRunStatus
    accounting: Optional[WireMobRunAccounting] = None
    outputs: Optional[dict[str, Any]] = None
    result: Optional[Any] = None


@dataclass
class WireWorkGraphFlowWorkRef:
    """Wire payload for WireWorkGraphFlowWorkRef."""
    item_id: str
    namespace: str
    realm_id: str


@dataclass
class WireWorkGraphFlowExecutionBinding:
    """Redacted, typed reverse linkage from one canonical Mob Flow run to its
durable WorkGraph execution attempt. Activation parameters and execution
principals are intentionally absent from this public projection."""
    binding_id: str
    binding_revision: int
    created_at: str
    evidence_id: str
    flow_config_digest: str
    flow_id: str
    lifecycle_phase: WireWorkExecutionLifecyclePhase
    mob_id: str
    run_id: str
    work_ref: WireWorkGraphFlowWorkRef
    supersedes: Optional[str] = None


@dataclass
class WirePeerConnectivitySnapshot:
    """Live connectivity summary for a member's currently wired peers. Mirrors
`meerkat_mob::MobPeerConnectivitySnapshot`."""
    reachable_peer_count: int
    unknown_peer_count: int
    unreachable_peers: Optional[list[WireUnreachablePeer]] = None


@dataclass
class WireUnreachablePeer:
    """One currently wired peer that is known to be unreachable."""
    peer: str
    reason: Optional[str] = None


@dataclass
class WireMobError:
    """Typed mob error projection for wire surfaces. Carries the closed failure
class alongside the human-readable message so consumers branch on the typed
`code` rather than parsing the free-form `message`. Reuses
[`MobSpawnManyFailureCause`] as the canonical closed mob-error vocabulary."""
    code: MobSpawnManyFailureCause
    message: str


@dataclass
class MobEnsureMemberParams:
    """Request payload for `mob/ensure_member`."""
    mob_id: str
    spec: MobMemberSpecWire


@dataclass
class MobEnsureMemberResult:
    """Response payload for `mob/ensure_member`."""
    outcome: dict[str, MobSpawnReceiptWire] | dict[str, MobMemberListEntryWire]


@dataclass
class MobReconcileParams:
    """Request payload for `mob/reconcile`."""
    mob_id: str
    desired: Optional[list[MobMemberSpecWire]] = None
    options: Optional[MobReconcileOptionsWire] = None


@dataclass
class MobReconcileResult:
    """Response payload for `mob/reconcile`."""
    report: MobReconcileReportWire


@dataclass
class MobListMembersMatchingParams:
    """Request payload for `mob/list_members_matching`."""
    mob_id: str
    filter: Optional[dict[str, Any]] = None


@dataclass
class MobListMembersMatchingResult:
    """Response payload for `mob/list_members_matching`. Each member is the raw
roster entry JSON."""
    members: Optional[list[Any]] = None


@dataclass
class MobReportingMember:
    """A member whose dispatched work reported to the session of a member that
was retired or released: one that member seated with its member tools.
Its dispatches are refused from then on, until the host releases it
(`mob/release_member`) and its next delivery wakes it."""
    agent_identity: str
    mob_id: str


@dataclass
class MobRetireResult:
    """Response payload for `mob/retire`."""
    retired: bool


@dataclass
class MobRetireMemberResult:
    """The whole answer of `mob/retire`: `retired`, as the released
`MobRetireResult` carries it, plus `reporting_members`.

The typed contract of the method (the RPC method catalog and the
generated SDK contracts) names `MobRetireResult`, as the last release
did; that type reads this answer and ignores the list. This type is what
the call answers on the wire, and what the SDKs' `with_result` retire
methods return."""
    retired: bool
    reporting_members: Optional[list[MobReportingMember]] = None


@dataclass
class MobReleaseMemberParams:
    """Request payload for `mob/release_member`: the member to release, and
optionally the session the caller expects that member to be on.

Without `expected_session_id` the call is the ordinary release of the
member that holds the seat when the call is handled. With it the call
releases that member only while the seat's occupant is on exactly that
session; when it is not (another member holds the identity now, or the
seat is empty) the call releases nobody and does nothing else
(`release: "stale"` in the answer). A match is no evidence of an earlier
release: a matching call is a release in its own right, of the member
that holds the seat now. A caller that sends the `session_id` of an
earlier answer here cannot act on a member seated since."""
    agent_identity: str
    mob_id: str
    expected_session_id: Optional[str] = None


@dataclass
class MobKeepNotRecorded:
    """What a release of a member did not record, and why: the call went on to
the keep, the member's mob was created by a member whose session is
archived, and this call did not record that the host keeps the mob.

It says what this call did not record. It says nothing of what a later
start of the host does with the mob."""
    reason: MobKeepNotRecordedReason


@dataclass
class MobReleaseMemberResult:
    """Response payload for `mob/release_member`: the member the release was
asked for, and what the call did. Two facts, answered apart: what the
call did to the member (`release`), and whether the call recorded that
the host keeps the member's mob (`mob_kept`, `keep_not_recorded`). A
refusal of the release is an error, with nothing released and nothing
recorded. A released member stays seated on its session and its next
delivery wakes it."""
    agent_identity: str
    mob_id: str
    release: MobReleaseOutcome
    keep_not_recorded: Optional[MobKeepNotRecorded] = None
    mob_kept: Optional[bool] = None
    reporting_members: Optional[list[MobReportingMember]] = None
    session_id: Optional[str] = None


@dataclass
class MobRespawnParams:
    """Request payload for `mob/respawn`."""
    agent_identity: str
    mob_id: str
    initial_message: Optional[WireContentInput] = None


@dataclass
class MobRespawnResult:
    """Response payload for `mob/respawn`."""
    receipt: dict[str, Any]
    status: Literal['completed', 'topology_restore_failed']
    failed_peer_ids: Optional[list[str]] = None


@dataclass
class MobWireResult:
    """Response payload for `mob/wire`."""
    wired: bool


@dataclass
class MobWireMembersBatchEdge:
    """One local-member edge in `mob/wire_members_batch`."""
    a: str
    b: str


@dataclass
class MobWireMembersBatchParams:
    """Request payload for `mob/wire_members_batch`."""
    edges: list[MobWireMembersBatchEdge]
    mob_id: str


@dataclass
class MobWireMembersBatchResult:
    """Response payload for `mob/wire_members_batch`."""
    already_wired: list[MobWireMembersBatchEdge]
    requested: int
    wired: list[MobWireMembersBatchEdge]


@dataclass
class MobUnwireResult:
    """Response payload for `mob/unwire`."""
    unwired: bool


@dataclass
class MobMembersResult:
    """Response payload for `mob/members`."""
    members: list[MobMemberListEntryWire]
    mob_id: str


@dataclass
class MobMemberToolDeclarationParams:
    """Wire payload for MobMemberToolDeclarationParams."""
    agent_identity: str
    mob_id: str


@dataclass
class MobMemberToolDeclarationResult:
    """Wire payload for MobMemberToolDeclarationResult."""
    agent_identity: str
    convergence: WireIdentityConvergenceStatus
    declaration: WireMemberToolDeclaration
    desired_intent_revision: int
    mob_id: str


@dataclass
class MobApplyMemberToolDeclarationParams:
    """Wire payload for MobApplyMemberToolDeclarationParams."""
    agent_identity: str
    convergence: WireIdentityConvergenceMode
    declaration: WireMemberToolDeclaration
    expected_intent_revision: int
    mob_id: str
    request_id: str


@dataclass
class MobApplyMemberToolDeclarationResult:
    """Wire payload for MobApplyMemberToolDeclarationResult."""
    commit: WireMemberToolCommitOutcome
    convergence: WireIdentityConvergenceStatus


@dataclass
class MobAdoptMemberIdentityDeclarationParams:
    """Wire payload for MobAdoptMemberIdentityDeclarationParams."""
    agent_identity: str
    convergence: WireIdentityConvergenceMode
    declaration_revision: int
    declaration_scope: str
    member: WireIdentityProfileMemberDeclaration
    mob_id: str
    owned_wiring: list[WireDesiredIdentityEdge]
    precondition: WireIdentityAdoptionPrecondition
    request_id: str
    session: WireDesiredSessionTarget
    wiring_custody: Optional[Literal['external_managed', 'identity_owned']] = None


@dataclass
class MobAdoptMemberIdentityDeclarationResult:
    """Wire payload for MobAdoptMemberIdentityDeclarationResult."""
    adoption: WireIdentityAdoptionOutcome
    convergence: WireIdentityConvergenceStatus


@dataclass
class MobResolveIdentityConvergenceBlockParams:
    """Wire payload for MobResolveIdentityConvergenceBlockParams."""
    agent_identity: str
    convergence: WireIdentityConvergenceMode
    expected_desired_revision: int
    mob_id: str
    observed_active_revision: int
    request_id: str


@dataclass
class MobResolveIdentityConvergenceBlockResult:
    """Wire payload for MobResolveIdentityConvergenceBlockResult."""
    convergence: WireIdentityConvergenceStatus
    outcome: WireIdentityConvergenceResolutionOutcome


@dataclass
class MobEventsParams:
    """Request payload for `mob/events`."""
    mob_id: str
    after_cursor: Optional[int] = None
    limit: Optional[int] = None
    strict: Optional[bool] = None


@dataclass
class MobEventsResult:
    """Response payload for `mob/events`."""
    events: list[Any]


@dataclass
class MobMemberSendParams:
    """Request payload for host-side mob member delivery."""
    agent_identity: str
    content: WireContentInput
    mob_id: str
    handling_mode: Optional[WireHandlingMode] = None
    idempotency_key: Optional[str] = None
    render_metadata: Optional[dict[str, Any]] = None


@dataclass
class WireContinuationReceipt:
    """The receipt of a keyed member send: the durable continuation it was
committed as, and that continuation's delivery status when answered."""
    committed_at_ms: int
    delivery_id: str
    status: WireContinuationStatus


@dataclass
class WireMemberInputAdmission:
    """The member session's admission of a sent input: the same pair a keyed
send's `admitted` status names. `input_id` is the id the runtime
admitted, never a requested one."""
    input_id: str
    session_id: str


@dataclass
class MobMemberSendResult:
    """Response payload for host-side mob member delivery."""
    agent_identity: str
    handling_mode: WireHandlingMode
    member_ref: WireMemberRef
    mob_id: str
    admission: Optional[WireMemberInputAdmission] = None
    continuation: Optional[WireContinuationReceipt] = None


@dataclass
class MobIngressInteractionParams:
    """Request payload for `mob/ingress_interaction`.

This is the ergonomic "ensure an ingress member, then deliver user input"
path. It composes the existing declarative roster and member-send
semantics without introducing a separate thread/project runtime."""
    content: WireContentInput
    mob_id: str
    spec: MobMemberSpecWire
    handling_mode: Optional[WireHandlingMode] = None
    render_metadata: Optional[dict[str, Any]] = None


@dataclass
class MobIngressInteractionResult:
    """Response payload for `mob/ingress_interaction`."""
    agent_identity: str
    delivery: MobMemberSendResult
    ensure_outcome: dict[str, MobSpawnReceiptWire] | dict[str, MobMemberListEntryWire]
    events_after_cursor: int
    latest_event_cursor: int
    member_ref: WireMemberRef
    mob_id: str


@dataclass
class MobAppendSystemContextParams:
    """Request payload for `mob/append_system_context`.

Appends one ordinary durable ordered System message to the member session
at the admitted transcript boundary. The text is preserved exactly."""
    agent_identity: str
    mob_id: str
    text: str
    idempotency_key: Optional[str] = None
    source: Optional[str] = None


@dataclass
class MobAppendSystemContextResult:
    """Response payload for `mob/append_system_context`."""
    agent_identity: str
    mob_id: str
    status: Literal['applied', 'duplicate']


@dataclass
class MobFlowsResult:
    """Response payload for `mob/flows`."""
    flows: list[str]
    mob_id: str


@dataclass
class MobRunParams:
    """Request payload for `mob/run`.

Starts the pack's callable flow. `flow_id` defaults to `main`; `prompt` is
sugar for `params.prompt` when the caller does not provide that key."""
    mob_id: str
    flow_id: Optional[str] = None
    params: Optional[Any] = None
    prompt: Optional[str] = None


@dataclass
class MobFlowRunParams:
    """Request payload for `mob/flow_run`."""
    flow_id: str
    mob_id: str
    params: Optional[Any] = None


@dataclass
class MobFlowRunResult:
    """Response payload for `mob/flow_run`."""
    run_id: str


@dataclass
class MobFlowStatusParams:
    """Request payload for `mob/flow_status`."""
    mob_id: str
    run_id: str


@dataclass
class MobFlowStatusResult:
    """Response payload for `mob/flow_status`.

`run` is `None` when the requested run id has no persisted run."""
    execution_binding: Optional[WireWorkGraphFlowExecutionBinding] = None
    run: Optional[WireMobRun] = None


@dataclass
class MobRunResultParams:
    """Request payload for `mob/run_result`."""
    mob_id: str
    run_id: str


@dataclass
class MobRunResult:
    """Response payload for `mob/run_result`.

`run` is `None` when the requested run id has no persisted run."""
    run: Optional[WireMobRunResultEnvelope] = None


@dataclass
class MobFlowCancelParams:
    """Request payload for `mob/flow_cancel`."""
    mob_id: str
    run_id: str


@dataclass
class MobFlowCancelResult:
    """Response payload for `mob/flow_cancel`."""
    canceled: bool


@dataclass
class MobSpawnHelperParams:
    """Request payload for `mob/spawn_helper`."""
    max_text_bytes: int
    mob_id: str
    prompt: str
    result_label: str
    agent_identity: Optional[str] = None
    auth_binding: Optional[WireAuthBindingRef] = None
    backend: Optional[WireMobBackendKind] = None
    model_override: Optional[str] = None
    role_name: Optional[str] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None


@dataclass
class MobForkHelperParams:
    """Request payload for `mob/fork_helper`."""
    max_text_bytes: int
    mob_id: str
    prompt: str
    result_label: str
    source_member_id: str
    agent_identity: Optional[str] = None
    auth_binding: Optional[WireAuthBindingRef] = None
    backend: Optional[WireMobBackendKind] = None
    fork_context: Optional[Any] = None
    model_override: Optional[str] = None
    role_name: Optional[str] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None


@dataclass
class MobHelperResult:
    """Response payload for `mob/spawn_helper` and `mob/fork_helper`."""
    agent_identity: str
    bounded_result: dict[str, Any]
    member_ref: WireMemberRef
    output: str
    session_id: str
    tokens_used: int
    tool_calls: int
    turns: int
    usage: dict[str, Any]
    retirement_error: Optional[str] = None


@dataclass
class MobForkMemberParams:
    """Request payload for `mob/fork_member`: fork a member's session at a
message boundary and seat the fork as a new member."""
    agent_identity: str
    mob_id: str
    source_member_id: str
    message_index: Optional[int] = None
    profile: Optional[str] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None


@dataclass
class MobForkMemberResult:
    """Response payload for `mob/fork_member`."""
    agent_identity: str
    member_ref: WireMemberRef
    message_count: int
    session_id: str
    source_session_id: str


@dataclass
class MobForceCancelResult:
    """Response payload for `mob/force_cancel`."""
    cancelled: bool


@dataclass
class MobTurnStartParams:
    """Request payload for `mob/turn_start`.

`provider_params` and `auth_binding` carry the canonical Inherit/Set/Clear
tri-state via [`WireTurnMetadataOverride`]; unknown fields (including the
retired `clear_*` split wire form) fail closed at the serde boundary via
`deny_unknown_fields`, which also keeps the emitted JSON Schema's
`additionalProperties: false` aligned with the deserializer."""
    agent_identity: str
    mob_id: str
    prompt: WireContentInput
    additional_instructions: Optional[list[str]] = None
    auth_binding: Optional[dict[str, Any]] = None
    injected_context: Optional[list[WireContentInput]] = None
    keep_alive: Optional[bool] = None
    max_tokens: Optional[int] = None
    model: Optional[str] = None
    output_schema: Optional[Any] = None
    provider: Optional[str] = None
    provider_params: Optional[dict[str, Any]] = None
    reasoning_effort: Optional[dict[str, Any]] = None
    self_hosted_server_id: Optional[str] = None
    session_events: Optional[bool] = None
    skill_refs: Optional[list[SkillKey]] = None
    structured_output_retries: Optional[int] = None
    system_prompt: Optional[str] = None
    transient_turn_context: Optional[str] = None
    turn_tool_overlay: Optional[PublicTurnToolOverlay] = None


@dataclass
class MobMemberStatusResult:
    """Response payload for `mob/member_status`."""
    is_final: bool
    member_ref: WireMemberRef
    status: WireMobMemberStatus
    tokens_used: int
    activity: Optional[dict[str, Any]] = None
    comms_reachability: Optional[WireReachability] = None
    control_reachability: Optional[WireReachability] = None
    current_session_id: Optional[str] = None
    custody_deferred: Optional[WireMemberCustodyDeferral] = None
    detached_jobs: Optional[dict[str, Any]] = None
    error: Optional[str] = None
    external_member: Optional[Any] = None
    freshness_reason: Optional[str] = None
    kickoff: Optional[Any] = None
    last_seen_ms: Optional[int] = None
    lifecycle_capabilities: Optional[WireMemberLifecycleCapabilities] = None
    non_portable_disabled: Optional[list[WireNonPortableResourceKind]] = None
    output_preview: Optional[str] = None
    peer_connectivity: Optional[WirePeerConnectivity] = None
    placement: Optional[WireHostRef] = None
    preview_unavailable: Optional[WireMemberPreviewUnavailable] = None
    progress: Optional[WireMemberProgressSnapshot] = None
    registration_refusal: Optional[WireMemberRegistrationHookCall] = None
    resolved_capabilities: Optional[WireResolvedModelCapabilities] = None


@dataclass
class MobMemberInboxParams:
    """Request payload for `mob/member_inbox`."""
    agent_identity: str
    mob_id: str
    ended_tail: Optional[int] = None


@dataclass
class MobMemberInboxResult:
    """Response payload for `mob/member_inbox`: one member's inbox as the caller
is shown it. No row holds the content of a message, and the answer holds
no total and no count of what it leaves out."""
    agent_identity: str
    completeness: WireMemberInboxCompleteness
    delivered: WireMemberInboxDeliveredPart
    ended: WireMemberInboxInputsPart
    mob_id: str
    queued: WireMemberInboxQueuedPart
    running: WireMemberInboxInputsPart
    waiting: WireMemberInboxInputsPart
    senders: Optional[list[WireMemberInboxSenderCounts]] = None


@dataclass
class MobSnapshotResult:
    """Response payload for `mob/snapshot`."""
    members: list[MobMemberListEntryWire]
    mob_id: str
    status: Literal['Creating', 'Running', 'Stopped', 'Completed', 'Destroyed']


@dataclass
class MobDestroyResult:
    """Response payload for `mob/destroy`."""
    destroy_report: WireMobDestroyReport
    mob_id: str
    ok: bool


@dataclass
class SupervisorRotationReportWire:
    """Confirmed supervisor rotation report returned by `mob/rotate_supervisor`."""
    current_epoch: int
    previous_epoch: int
    public_peer_id: str


@dataclass
class MobRotateSupervisorResult:
    """Response payload for `mob/rotate_supervisor`."""
    mob_id: str
    ok: bool
    report: SupervisorRotationReportWire


@dataclass
class MobRestoreRetryResult:
    """Response payload for `mob/restore_retry`."""
    mob_id: str
    outcome: WireMobRestoreRetryOutcome


@dataclass
class MobStandingResult:
    """Response payload for `mob/standing`."""
    mob_id: str
    standing: WireMobStanding
    causes: Optional[list[WireMobUnknownCause]] = None
    composed: Optional[WireMobStandingComposed] = None
    counts: Optional[WireMobStandingCounts] = None
    reason: Optional[WireMobStandingReason] = None


@dataclass
class WireMobStandingCounts:
    """The four counts an idle close reads, as diagnostics of a `mob/standing`
answer. All four at zero is not by itself idle: `standing` says."""
    foreground_owners: int
    parked_admission: int
    roster_transitions: int
    runs: int


@dataclass
class WireMobStandingComposed:
    """The mark of a standing the host composed, and the mob's own answer
beside it.

A mob's actor reads its own members and nothing outside them: while a
member of the mob owns a mob with seated members, the actor answers
`unknown` with the one cause `owned_mob_members_unread`. A host that
serves the mob can read it together with the mobs its members own or
created and answer `idle` or `busy` over all of them. Such an answer
carries this mark, and an answer that is the mob's own, as its actor
observed it, never does. The mark holds what the mob's own observation
said, so the answer keeps both: `unknown` with that cause, or `idle`
once the sessions that seated those members were registered anew (the
mob was unloaded and loaded again, or the host restarted). It stands
only beside a composed `idle` or `busy`."""
    own_standing: WireMobStanding
    own_causes: Optional[list[WireMobUnknownCause]] = None


@dataclass
class MobClaimCallbackRouteParams:
    """Request payload for `mob/claim_callback_route`."""
    claim_token: str = field(repr=False)
    mob_id: str


@dataclass
class MobClaimCallbackRouteResult:
    """Response payload for `mob/claim_callback_route`: the calling connection
now holds the mob's member callback route."""
    mob_id: str


@dataclass
class MobSubmitWorkParams:
    """Request payload for `mob/submit_work`.

Identifies the member through the opaque [`WireMemberRef`] handle the
server resolves against the live roster — callers do not pass
`generation` or `fence_token`."""
    content: WireContentInput
    member_ref: WireMemberRef
    injected_context: Optional[list[WireContentInput]] = None
    objective_id: Optional[str] = None
    origin: Optional[Literal['external', 'internal']] = None
    transient_turn_context: Optional[str] = None
    work_ref: Optional[str] = None


@dataclass
class MobSubmitWorkResult:
    """Response payload for `mob/submit_work`."""
    member_ref: WireMemberRef
    mob_id: str
    work_ref: str
    objective_id: Optional[str] = None


@dataclass
class MobConcludeObjectiveParams:
    """Explicitly concludes one machine-owned kickoff objective."""
    member_ref: WireMemberRef
    objective_id: str
    outcome: str


@dataclass
class MobConcludeObjectiveResult:
    """Wire payload for MobConcludeObjectiveResult."""
    concluded: bool
    member_ref: WireMemberRef
    objective_id: str


@dataclass
class MobCancelWorkParams:
    """Request payload for `mob/cancel_work`."""
    mob_id: str
    work_ref: str


@dataclass
class MobCancelWorkResult:
    """Response payload for `mob/cancel_work`."""
    mob_id: str
    ok: bool


@dataclass
class MobCancelAllWorkParams:
    """Request payload for `mob/cancel_all_work`."""
    member_ref: WireMemberRef


@dataclass
class MobCancelAllWorkResult:
    """Response payload for `mob/cancel_all_work`."""
    mob_id: str
    ok: bool


@dataclass
class MobWaitParams:
    """Shared request payload for mob readiness waits."""
    mob_id: str
    member_ids: Optional[list[str]] = None
    timeout_ms: Optional[int] = None


@dataclass
class MobWaitMembersResult:
    """Response payload for `mob/wait_kickoff` and `mob/wait_ready`."""
    members: list[Any]


@dataclass
class MobProfileCreateParams:
    """Request payload for `mob/profile/create`."""
    name: str
    profile: MobProfileInput


@dataclass
class MobProfileNameParams:
    """Request payload for `mob/profile/get`."""
    name: str


@dataclass
class MobProfileLookupResult:
    """Stored realm profile projection returned by `mob/profile/*`."""
    name: str
    created_at: Optional[str] = None
    not_found: Optional[bool] = None
    profile: Optional[WireMobProfile] = None
    revision: Optional[int] = None
    updated_at: Optional[str] = None


@dataclass
class MobProfileListResult:
    """Response payload for `mob/profile/list`."""
    profiles: list[MobProfileLookupResult]


@dataclass
class MobProfileUpdateParams:
    """Request payload for `mob/profile/update`."""
    expected_revision: int
    name: str
    profile: MobProfileInput


@dataclass
class MobProfileDeleteParams:
    """Request payload for `mob/profile/delete`."""
    expected_revision: int
    name: str


@dataclass
class MobProfileDeleteResult:
    """Response payload for `mob/profile/delete`."""
    deleted_revision: int
    name: str


@dataclass
class MobStreamOpenParams:
    """Request payload for `mob/stream_open`."""
    mob_id: str
    agent_identity: Optional[str] = None
    cursor: Optional[MobStreamCursor] = None


@dataclass
class MobStreamOpenResult:
    """Response payload for `mob/stream_open`."""
    opened: bool
    stream_id: str


@dataclass
class MobStreamCloseParams:
    """Request payload for `mob/stream_close`."""
    stream_id: str


@dataclass
class MobStreamCloseResult:
    """Response payload for `mob/stream_close`."""
    already_closed: bool
    closed: bool
    stream_id: str


@dataclass
class MobGrantScopesParams:
    """Request payload for `mob/grant_scopes`."""
    mob_id: str
    principal: str
    scopes: list[WireControlScope]
    expires_at_ms: Optional[int] = None


@dataclass
class MobGrantScopesResult:
    """Response payload for `mob/grant_scopes`."""
    record: WireGrantRecord


@dataclass
class MobRevokeScopesParams:
    """Request payload for `mob/revoke_scopes`. `scopes: None` revokes the
principal's entire grant."""
    mob_id: str
    principal: str
    scopes: Optional[list[WireControlScope]] = None


@dataclass
class MobRevokeScopesResult:
    """Response payload for `mob/revoke_scopes`."""
    removed: bool


@dataclass
class MobGrantsResult:
    """Response payload for `mob/grants`."""
    grants: list[WireGrantRecord]


@dataclass
class MobMemberHistoryParams:
    """Request payload for `mob/member_history`."""
    agent_identity: str
    mob_id: str
    from_index: Optional[int] = None
    limit: Optional[int] = None


@dataclass
class MobMemberHistoryResult:
    """Response payload for `mob/member_history`. Pagination facts live inside
`page` (one owner); this envelope adds the placement/provenance facts
only the controlling host knows."""
    generation: int
    page: WireMemberHistoryPageBody
    provenance: WireProjectionProvenance
    placement: Optional[WireHostRef] = None


@dataclass
class MobMemberJobParams:
    """Request payload for `mob/member_job`: one durable job of one mob member,
read by member.

`member_ref` is the opaque [`WireMemberRef`] of the member (its mob and
its identity) and `job_id` the job's id, as a retirement names it or a
job read returned it. The answer is [`MobMemberJobResult`]: the job as
`jobs/get` answers it, and why its cancel was requested. A job is
answered only when the mob's own records hold its origin session as a
session of that member; every other case (an unknown job, a job of
another member or another mob, a member or a mob that does not exist, a
caller the mob does not let read the member's history) is answered
exactly as `jobs/get` answers an unknown job id."""
    job_id: str
    member_ref: WireMemberRef


@dataclass
class MobMemberJobResult:
    """Response payload for `mob/member_job`: the job as `jobs/get` answers it,
and why its cancel was requested where the request named a cause.

`cancel_cause` is absent for a job with no cancel request and for a
request that named no cause (a caller's own cancel, or a request recorded
before the cause existed); the answer is then the result of `jobs/get`,
member for member."""
    job: JobSummary
    cancel_cause: Optional[WireJobCancelCause] = None


@dataclass
class WireMemberHistoryPageBody:
    """Shared transcript page body used by both the bridge
`MemberHistoryPage` reply and the console `mob/member_history` result —
same page shape for local and remote members."""
    complete: bool
    from_index: int
    message_count: int
    messages: list[WireHistoryRow]
    next_index: Optional[int] = None


@dataclass
class MobHostsResult:
    """Response payload for `mob/hosts`."""
    hosts: list[MobHostStatus]


@dataclass
class MobHostStatus:
    """One tracked host row for `mob/hosts` (A13).

`endpoint`, `authority_epoch`, and `capabilities` are the CommitHostBind
facts — present for `Bound` hosts, typed-absent for a `Requested`-phase
host (an open or failed bind window commits nothing; fabricating empty
values would launder ceremony state into committed facts).

`control_reachability`/`last_seen_ms`/`freshness_reason` are fed by the
observer-local periodic `HostStatus` driver shared with orphan
reconciliation. They remain typed-absent until the first observation and
never become durable membership facts."""
    bind_phase: WireHostBindPhase
    host_id: WireHostRef
    materialized_member_count: int
    authority_epoch: Optional[int] = None
    capabilities: Optional[WireHostCapabilityFlags] = None
    control_reachability: Optional[WireReachability] = None
    endpoint: Optional[str] = None
    freshness_reason: Optional[str] = None
    last_seen_ms: Optional[int] = None


@dataclass
class WireHostCapabilityFlags:
    """Wire mirror of the DSL `HostCapabilityFlags` single enumeration (§6.1) —
the machine owns the fact; this is its console projection.

Field vocabulary matches the machine maps and the domain
`HostCapabilityReport` exactly (ADJ-P7-1, FLAG-A2): `u64` protocol bounds
and an OPEN `BTreeSet<String>` provider vocabulary — a newer member host
advertising a provider this build's enum lacks must stay representable
(no silent caps)."""
    approval_forwarding: bool
    autonomous_members: bool
    durable_sessions: bool
    engine_version: str
    hard_cancel_member: bool
    mcp: bool
    memory_store: bool
    protocol_max: int
    protocol_min: int
    live_endpoint: Optional[str] = None
    member_work_orders: Optional[bool] = None
    resolvable_providers: Optional[list[str]] = None
    tracked_input_cancel: Optional[bool] = None


@dataclass
class MobRouteInstallsResult:
    """Response payload for the route-install status projection."""
    complete: bool
    outstanding: list[WireRouteInstallObligation]
    outstanding_external: Optional[list[WireExternalRouteInstallObligation]] = None


@dataclass
class WireRouteInstallObligation:
    """One outstanding cross-host route-install obligation."""
    edge_a: str
    edge_b: str
    host: WireHostRef


@dataclass
class WireExternalRouteInstallObligation:
    """One outstanding host route install for an external-peer edge whose local
member is placed on `host`."""
    host: WireHostRef
    local: str
    peer_id: str
    peer_name: str


@dataclass
class MobBindHostParams:
    """Request payload for `mob/bind_host`."""
    descriptor: WireHostBindingDescriptor
    mob_id: str


@dataclass
class MobBindHostResult:
    """Response payload for `mob/bind_host`."""
    authority_epoch: int
    capabilities: WireHostCapabilityFlags
    host_id: WireHostRef


@dataclass
class MobRevokeHostParams:
    """Request payload for `mob/revoke_host`."""
    host_id: WireHostRef
    mob_id: str


@dataclass
class MobRevokeHostResult:
    """Response payload for `mob/revoke_host`."""
    host_id: WireHostRef
    released_members: list[str]


@dataclass
class MobHardCancelParams:
    """Request payload for `mob/hard_cancel_member` (DEC-P6E-8). `reason` is
REQUIRED: the handle verb demands one, and a handler-minted default
string would be handler-owned meaning (DEC-P7A-2)."""
    agent_identity: str
    mob_id: str
    reason: str


@dataclass
class MobHardCancelResult:
    """Response payload for `mob/hard_cancel_member`. A dedicated type (not
[`MobForceCancelResult`] reuse) so the hard/force distinction stays
legible in SDK type names (DEC-P7A-2)."""
    cancelled: bool


@dataclass
class MobStopMemberRunParams:
    """Parameters for `mob/stop_member_run`."""
    agent_identity: str
    mob_id: str
    reason: str
    run_id: str


@dataclass
class MobStopMemberRunResult:
    """Result for `mob/stop_member_run` and its REST route."""
    agent_identity: str
    mob_id: str
    receipt: WireRunStopReceipt


@dataclass
class MobCompactMemberParams:
    """Parameters for `mob/compact_member`."""
    agent_identity: str
    mob_id: str


@dataclass
class MobCompactMemberResult:
    """Result for `mob/compact_member`."""
    agent_identity: str
    mob_id: str
    outcome: WireCompactionRequestOutcome


@dataclass
class MobMemberLiveOpenParams:
    """Request payload for `mob/member_live_open` (§16.4). Result reuses
`LiveOpenResult` verbatim."""
    agent_identity: str
    mob_id: str
    execution_identity: Optional[dict[str, Any]] = None
    transport: Optional[LiveOpenTransport] = None
    turning_mode: Optional[RealtimeTurningMode] = None


@dataclass
class MobMemberLiveChannelParams:
    """Request payload for `mob/member_live_close`. Close-what-you-name
(ADJ-P6B-15): `channel_id` is REQUIRED — a reconciling console can never
race-kill a channel a concurrent legitimate open just minted. The status
read has its own params type ([`MobMemberLiveStatusParams`]) because its
`channel_id` is optional by contract."""
    agent_identity: str
    channel_id: str
    mob_id: str


@dataclass
class MobMemberLiveStatusParams:
    """Request payload for `mob/member_live_status` (§16.9, ADJ-P6B-2).
`channel_id: None` IS the reply-loss discovery primitive — it resolves
"the member's active channel" on the owning host, so an orphaned open's
id can be discovered and closed. A dedicated type (not
[`MobMemberLiveChannelParams`]) so the wire cannot amputate the
discovery read (DEC-P7A-2)."""
    agent_identity: str
    mob_id: str
    channel_id: Optional[str] = None


@dataclass
class MobMemberLiveControlParams:
    """Request payload for `mob/member_live_control`."""
    agent_identity: str
    channel_id: str
    mob_id: str
    verb: BridgeLiveControlVerb


@dataclass
class AuthBindingRef:
    """Session-facing reference to a binding inside a realm.

`AuthBindingRef` is purely structural — it does NOT carry a `"realm:binding"`
string form. Wave-b deleted `parse` and `Display` so that no code path
accidentally ferries the opaque join through the runtime. CLI input that
arrives as `"realm:binding[:profile]"` must be split at the CLI boundary
and constructed field-by-field."""
    binding: BindingId
    realm: RealmId
    origin: Optional[Any] = None
    profile: Optional[ProfileId] = None


@dataclass
class ModelFallbackConfig:
    """Ordered model failover policy used when a turn reaches a recoverable LLM
failure boundary.

Fallback is off unless explicitly enabled with a nonempty chain. A present
table replaces the inherited policy as a whole; a chain never enables it."""
    chain: Optional[list[ModelFallbackTarget]] = None
    enabled: Optional[bool] = None
    policy: Optional[ModelFallbackPolicy] = None


@dataclass
class ModelFallbackPolicy:
    """Request payload for ModelFallbackPolicy."""
    cross_provider: Optional[bool] = None
    min_context_headroom: Optional[float] = None
    require_tool_parity: Optional[bool] = None
    trigger_after_attempts: Optional[int] = None
    triggers: Optional[list[ModelFallbackTrigger]] = None


@dataclass
class ModelFallbackTarget:
    """One configured model fallback target."""
    model: str
    auth_binding: Optional[AuthBindingRef] = None
    provider: Optional[Provider] = None


@dataclass
class WireMobRuntimeConfig:
    """Request payload for WireMobRuntimeConfig."""
    model_fallback: Optional[ModelFallbackConfig] = None


@dataclass
class PublicTurnToolOverlay:
    """Public caller-safe per-turn tool overlay."""
    allowed_tools: Optional[list[ToolName]] = None
    blocked_tools: Optional[list[ToolName]] = None
    tool_choice_plan: Optional[list[ToolChoice]] = None


@dataclass
class MobDefinitionInput:
    """Public mob definition input for `mob/create`.

This mirrors the public creation contract shape. Runtime-owned lifecycle and
bookkeeping fields such as internal owner/runtime bindings,
`session_cleanup_policy`, `is_implicit`, and internal-only profile tool
bundles are intentionally not part of this schema.

Not `Eq`: `profiles` transitively carries float provider params."""
    id: str
    profiles: dict[str, MobProfileBindingInput]
    backend: Optional[MobBackendConfigInput] = None
    event_router: Optional[MobEventRouterConfigInput] = None
    flows: Optional[dict[str, MobFlowSpecInput]] = None
    image_generation_provider: Optional[Provider] = None
    limits: Optional[MobLimitsSpecInput] = None
    models: Optional[dict[str, CustomModelConfig]] = None
    orchestrator: Optional[MobOrchestratorInput] = None
    runtime: Optional[WireMobRuntimeConfig] = None
    skills: Optional[dict[str, MobSkillSourceInput]] = None
    spawn_policy: Optional[MobSpawnPolicyInput] = None
    supervisor: Optional[MobSupervisorSpecInput] = None
    topology: Optional[MobTopologySpecInput] = None
    wiring: Optional[MobWiringRulesInput] = None


@dataclass
class MobBackendConfigInput:
    """Request payload for MobBackendConfigInput."""
    default: Optional[WireMobBackendKind] = None
    external: Optional[MobExternalBackendConfigInput] = None


@dataclass
class MobEventRouterConfigInput:
    """Request payload for MobEventRouterConfigInput."""
    buffer_size: Optional[int] = None
    exclude_patterns: Optional[list[str]] = None
    include_patterns: Optional[list[str]] = None


@dataclass
class MobExternalBackendConfigInput:
    """Request payload for MobExternalBackendConfigInput."""
    address_base: str
    supervisor_bridge: Optional[Any] = None


@dataclass
class MobFlowSpecInput:
    """Request payload for MobFlowSpecInput."""
    description: Optional[str] = None
    root: Optional[MobFrameSpecInput] = None
    steps: Optional[dict[str, MobFlowStepInput]] = None


@dataclass
class MobFlowStepInput:
    """Request payload for MobFlowStepInput."""
    message: WireContentInput
    role: str
    allowed_tools: Optional[list[str]] = None
    blocked_tools: Optional[list[str]] = None
    branch: Optional[str] = None
    collection_policy: Optional[MobCollectionPolicyInput] = None
    condition: Optional[MobConditionExprInput] = None
    depends_on: Optional[list[str]] = None
    depends_on_mode: Optional[MobDependencyModeInput] = None
    dispatch_mode: Optional[MobDispatchModeInput] = None
    expected_schema_ref: Optional[str] = None
    failure_policy: Optional[MobFlowNodeFailurePolicyInput] = None
    output_format: Optional[MobStepOutputFormatInput] = None
    timeout_ms: Optional[int] = None


@dataclass
class MobFrameSpecInput:
    """Request payload for MobFrameSpecInput."""
    nodes: dict[str, MobFlowNodeInput]


@dataclass
class MobLimitsSpecInput:
    """Request payload for MobLimitsSpecInput."""
    cancel_grace_timeout_ms: Optional[int] = None
    max_active_frames: Optional[int] = None
    max_active_nodes: Optional[int] = None
    max_flow_duration_ms: Optional[int] = None
    max_frame_depth: Optional[int] = None
    max_orphaned_turns: Optional[int] = None
    max_step_retries: Optional[int] = None


@dataclass
class MobOrchestratorInput:
    """Request payload for MobOrchestratorInput."""
    profile: str


@dataclass
class MobProfileInput:
    """Request payload for MobProfileInput."""
    model: str
    auto_compact_threshold: Optional[int] = None
    backend: Optional[WireMobBackendKind] = None
    durable: Optional[bool] = None
    external_addressable: Optional[bool] = None
    image_generation_provider: Optional[Provider] = None
    max_inline_peer_notifications: Optional[int] = None
    model_fallback: Optional[ModelFallbackConfig] = None
    output_schema: Optional[OutputSchema] = None
    peer_description: Optional[str] = None
    provider: Optional[Provider] = None
    provider_params: Optional[WireProviderParamsOverride] = None
    resume_overrides: Optional[list[WireMobResumeOverrideField]] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None
    self_hosted_server_id: Optional[str] = None
    skills: Optional[list[str]] = None
    tools: Optional[MobToolConfigInput] = None


@dataclass
class MobRoleWiringRuleInput:
    """Request payload for MobRoleWiringRuleInput."""
    a: str
    b: str


@dataclass
class MobSupervisorSpecInput:
    """Request payload for MobSupervisorSpecInput."""
    escalation_threshold: int
    role: str
    escalation_turn_timeout_ms: Optional[int] = None


@dataclass
class MobToolConfigInput:
    """Request payload for MobToolConfigInput."""
    builtins: Optional[bool] = None
    bundles: Optional[list[str]] = None
    comms: Optional[bool] = None
    deny: Optional[list[str]] = None
    grant_gated: Optional[WireGrantGatedTools] = None
    image_generation: Optional[bool] = None
    mcp: Optional[list[str]] = None
    memory: Optional[bool] = None
    mob: Optional[bool] = None
    placed_work_orders: Optional[bool] = None
    read_only: Optional[bool] = None
    schedule: Optional[bool] = None
    shell: Optional[bool] = None
    web_search: Optional[bool] = None
    workgraph: Optional[bool] = None


@dataclass
class MobTopologyRuleInput:
    """Request payload for MobTopologyRuleInput."""
    allowed: bool
    from_role: str
    to_role: str


@dataclass
class MobTopologySpecInput:
    """Request payload for MobTopologySpecInput."""
    mode: MobPolicyModeInput
    rules: list[MobTopologyRuleInput]


@dataclass
class MobWiringRulesInput:
    """Request payload for MobWiringRulesInput."""
    auto_wire_orchestrator: Optional[bool] = None
    role_wiring: Optional[list[MobRoleWiringRuleInput]] = None


@dataclass
class CustomModelConfig:
    """User-defined model registry entry (`[models.<id>]` in `config.toml` or a
mob definition).

Declares an uncatalogued model that an API provider serves so a single
definition feeds provider inference, compaction scaling, capability gates,
and call timeouts through the effective [`crate::ModelRegistry`].

Capability flags are conservative when omitted: an undeclared capability is
treated as absent rather than guessed from the model name."""
    provider: Provider
    call_timeout_secs: Optional[int] = None
    context_window: Optional[int] = None
    display_name: Optional[str] = None
    max_input_tokens: Optional[int] = None
    max_output_tokens: Optional[int] = None
    vision: Optional[bool] = None
    web_search: Optional[bool] = None


@dataclass
class MobMemberSpecWire:
    """Per-member spec for `mob/ensure_member` and the `desired` entries of
`mob/reconcile`.

Mirrors the essential, codegen-friendly fields of
`meerkat_mob::SpawnMemberSpec`. Complex sub-types (tool access policy,
budget split, inherited tool filter, override profile) are not on this
wire surface - callers that need that parity should use the non-declarative
`mob/spawn` method."""
    agent_identity: str
    profile: str
    additional_instructions: Optional[list[str]] = None
    auto_wire_parent: Optional[bool] = None
    backend: Optional[WireMobBackendKind] = None
    binding: Optional[WireRuntimeBinding] = None
    context: Optional[Any] = None
    initial_message: Optional[WireContentInput] = None
    labels: Optional[dict[str, str]] = None
    placement: Optional[WireHostRef] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None


@dataclass
class MobReconcileOptionsWire:
    """Options controlling a `mob/reconcile` pass."""
    retire_stale: Optional[bool] = None


@dataclass
class MobReconcileReportWire:
    """Summary produced by a `mob/reconcile` pass."""
    desired: Optional[list[str]] = None
    failures: Optional[list[MobReconcileFailureWire]] = None
    retained: Optional[list[str]] = None
    retired: Optional[list[str]] = None
    spawned: Optional[list[MobSpawnReceiptWire]] = None


@dataclass
class MobReconcileFailureWire:
    """Per-identity failure in a `mob/reconcile` pass."""
    agent_identity: str
    error: WireMobError
    stage: WireMobReconcileStage


@dataclass
class WireHostBindingDescriptor:
    """Host flavor of the `--comms-binding-out` descriptor: what `rkat mob host`
writes for the operator to hand to the controlling mob. Mirrors the
member descriptor's shape (typed Ed25519 identity, never a raw peer id)
with `kind: "host"` and the optional advertised live endpoint (DL5/DL6)."""
    address: str
    bootstrap_token: BridgeBootstrapToken
    identity: WireTrustedPeerIdentity
    kind: WireHostBindingDescriptorKind
    live_endpoint: Optional[str] = None


@dataclass
class WireGrantRecord:
    """One control-plane grant record (A9)."""
    principal: str
    scopes: list[WireControlScope]
    expires_at_ms: Optional[int] = None


@dataclass
class WireMemberLifecycleCapabilities:
    """Lifecycle capabilities available for a member at its placement (§19.L7)."""
    resume_after_restart: bool
    revisions: bool
    transcript_edits: bool


@dataclass
class ToolCategoryOverrides:
    """Administrative per-category member-tool intent.

This carrier deliberately keeps `Inherit`, `Enable`, and `Disable`
distinct. Materialization resolves each field through its existing
category owner; carrying the aggregate does not merge those owners."""
    builtins: Optional[ToolCategoryOverride] = None
    comms: Optional[ToolCategoryOverride] = None
    image_generation: Optional[ToolCategoryOverride] = None
    memory: Optional[ToolCategoryOverride] = None
    mob: Optional[ToolCategoryOverride] = None
    schedule: Optional[ToolCategoryOverride] = None
    shell: Optional[ToolCategoryOverride] = None
    web_search: Optional[ToolCategoryOverride] = None
    workgraph: Optional[ToolCategoryOverride] = None


@dataclass
class WireDesiredLocalCallbackTool:
    """Wire payload for WireDesiredLocalCallbackTool."""
    description: str
    input_schema: Any
    name: str


@dataclass
class WireMemberToolDeclaration:
    """Wire payload for WireMemberToolDeclaration."""
    application_policy: ApplicationToolPolicyBinding
    callback_tools: WireCallbackToolSetDeclaration
    category_overrides: ToolCategoryOverrides
    execution: WireMemberToolAccessDeclaration


@dataclass
class WireDesiredSessionTarget:
    """Wire payload for WireDesiredSessionTarget."""
    authority_policy: WireDesiredSessionAuthorityPolicy
    lineage_generation: int
    lineage_id: str
    session_id: str


@dataclass
class WireIdentityProfileMemberDeclaration:
    """Wire payload for WireIdentityProfileMemberDeclaration."""
    execution: WireDesiredExecution
    profile_name: str
    additional_instructions: Optional[list[str]] = None
    auth_binding: Optional[WireAuthBindingRef] = None
    budget_limits: Optional[BudgetLimits] = None
    context: Optional[WireOpaqueJson] = None
    external_addressable_override: Optional[bool] = None
    labels: Optional[dict[str, str]] = None
    model_override: Optional[str] = None
    profile_override: Optional[PortableProfile] = None
    required_env_keys: Optional[list[str]] = None
    required_local_callback_tools: Optional[list[WireDesiredLocalCallbackTool]] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None
    system_prompt_override: Optional[PortableSystemPrompt] = None
    tool_access_policy: Optional[WireResolvedToolAccessPolicy] = None


@dataclass
class WireDesiredIdentityEdge:
    """Wire payload for WireDesiredIdentityEdge."""
    a: str
    b: str


@dataclass
class WireIdentityConvergenceStatus:
    """Wire payload for WireIdentityConvergenceStatus."""
    agent_identity: str
    condition: WireIdentityConvergenceCondition
    observed_at_ms: int
    active_intent_revision: Optional[int] = None
    decision: Optional[WireIdentityReconcileDecision] = None
    desired_intent_revision: Optional[int] = None
    detail: Optional[str] = None


@dataclass
class BudgetLimits:
    """Resource limits for an agent run

# Two time horizons, one owner

[`Budget`] is the single owner of "may this run continue in time". It
carries two independent horizons because they answer different questions
and are measured from different epochs:

- [`BudgetLimits::max_duration`] is the **agent-lifetime** horizon. Its
  epoch is [`Budget::new`], which service-backed surfaces call once when the
  session's agent is built, not once per turn. It therefore spans every turn
  of that agent, including the idle wall-clock between turns.
- [`BudgetLimits::max_turn_duration`] is the **per-turn aggregate** horizon.
  Its epoch is re-armed by [`Budget::begin_turn`] at each run entry, so it
  bounds one turn end-to-end regardless of how many LLM calls, retries, and
  tool batches that turn contains.

Every segment of a turn already carries its own bound (per-call LLM timeout,
stream-inactivity watchdog, per-tool-call timeout). Before
`max_turn_duration` existed, the *sum* of those segments was unbounded: a
turn could legally spend an hour without any owner asking whether it was
allowed to. `max_turn_duration` is that owner."""
    max_duration: Optional[Duration] = None
    max_tokens: Optional[int] = None
    max_tool_calls: Optional[int] = None
    max_turn_duration: Optional[Duration] = None


@dataclass
class Duration:
    """Request payload for Duration."""
    nanos: int
    secs: int


@dataclass
class OutputSchema:
    """Configuration for structured output extraction.

When provided to an agent, the agent will perform an extraction turn after
completing the agentic work, forcing the LLM to output validated JSON that
conforms to the provided schema. [`RunResult::text`] remains the committed
main-turn output; extraction populates [`RunResult::structured_output`] on
success or [`RunResult::extraction_error`] on failure."""
    schema: MeerkatSchema
    compat: Optional[SchemaCompat] = None
    format: Optional[SchemaFormat] = None
    name: Optional[str] = None
    strict: Optional[bool] = None


@dataclass
class PortableProfile:
    """Portable projection of `meerkat_mob::Profile`.

`provider` is REQUIRED (R4): the member host never re-infers a provider
for the model id. There is no `backend` field — placement is not profile
vocabulary; `RuntimeBinding` is machine-owned."""
    model: str
    provider: Provider
    auto_compact_threshold: Optional[int] = None
    durable: Optional[bool] = None
    external_addressable: Optional[bool] = None
    image_generation_provider: Optional[Provider] = None
    max_inline_peer_notifications: Optional[int] = None
    model_fallback: Optional[ModelFallbackConfig] = None
    output_schema: Optional[WireOpaqueJson] = None
    peer_description: Optional[str] = None
    provider_params: Optional[WireProviderParamsOverride] = None
    resume_overrides: Optional[list[WireMobResumeOverrideField]] = None
    runtime_mode: Optional[WireMobRuntimeMode] = None
    self_hosted_server_id: Optional[str] = None
    skills: Optional[list[str]] = None
    tools: Optional[PortableToolConfig] = None


@dataclass
class PortableToolConfig:
    """Portable projection of `meerkat_mob::ToolConfig` category toggles.

Structural exclusions vs the domain type: no `rust_bundles` carrier
(in-process `Arc` dispatchers cannot travel) and no `mcp` name allowlist
(it gates the HOST-surface external-tools provider, which is
non-portable). `non_portable_disabled` is a reserved typed projection;
v1 rejects every non-portable category instead of silently disabling it,
so production v1 specs carry an empty list."""
    builtins: Optional[bool] = None
    comms: Optional[bool] = None
    deny: Optional[list[str]] = None
    image_generation: Optional[bool] = None
    mcp_servers: Optional[dict[str, PortableMcpDecl]] = None
    memory: Optional[bool] = None
    mob: Optional[bool] = None
    non_portable_disabled: Optional[list[WireNonPortableResourceKind]] = None
    read_only: Optional[bool] = None
    schedule: Optional[bool] = None
    shell: Optional[bool] = None
    web_search: Optional[bool] = None
    workgraph: Optional[bool] = None


@dataclass
class StructuredProviderExtension:
    """Typed non-semantic opaque bag for per-turn provider knobs that cannot be
fully typed without blocking a wave boundary. Explicitly marked
non-semantic and RMAT-exempt.

Use of this type is a deliberate boundary marker: content is passed
through without interpretation. Any consumer that needs to interpret the
content must promote the relevant structure into a proper typed variant
in its own wave.

Relocated from `meerkat_contracts::wire::runtime` into core so
`ProviderTag::Unknown { bag }` can name the bag without a cross-crate
cycle (adversarial review flaw 5). `meerkat-contracts` re-exports this
type so the wire path is preserved."""
    key: str
    namespace: str
    body: Optional[str] = None


@dataclass
class WireGeminiThinkingConfig:
    """Request payload for WireGeminiThinkingConfig."""
    include_thoughts: Optional[bool] = None
    thinking_budget: Optional[int] = None
    thinking_level: Optional[WireGeminiThinkingLevel] = None


@dataclass
class WireOpenAiPromptCacheOptions:
    """Request payload for WireOpenAiPromptCacheOptions."""
    mode: Optional[WireOpenAiPromptCacheMode] = None
    ttl: Optional[WireOpenAiPromptCacheTtl] = None


@dataclass
class WireProviderParamsOverride:
    """Typed wire projection of [`meerkat_core::lifecycle::run_primitive::ProviderParamsOverride`]."""
    max_output_tokens: Optional[int] = None
    provider_tag: Optional[WireProviderTag] = None
    reasoning: Optional[WireReasoningMode] = None
    reasoning_effort: Optional[Any] = None
    temperature: Optional[float] = None
    thinking_budget_tokens: Optional[int] = None
    top_p: Optional[float] = None


@dataclass
class MobStreamCursor:
    """A position in a mob member's event sequence: the `epoch` a member
`mob/stream_event` names and the `seq` of its event (`event.seq`)."""
    epoch: str
    seq: int


@dataclass
class WireMemberInboxQueuedRow:
    """An item the member's comms queue holds: arrived, not yet taken by the
runtime."""
    from_: WireMemberInboxSender
    kind: WireMemberInboxItemKind
    interaction_id: Optional[str] = None
    queued_at: Optional[str] = None


@dataclass
class WireMemberInboxInputRow:
    """One admitted input of the member, as its runtime's ledger holds it."""
    admitted_at: str
    from_: WireMemberInboxSender
    input_id: str
    phase: str
    updated_at: str
    admission_sequence: Optional[int] = None
    outcome: Optional[dict[str, Any]] = None


@dataclass
class WireMemberInboxDeliveredRow:
    """An item the member's comms queue handed off, among the most recent ones
of its sender."""
    from_: WireMemberInboxSender
    kind: WireMemberInboxItemKind
    outcome: WireMemberInboxDeliveredOutcome
    delivered_at: Optional[str] = None
    input_id: Optional[str] = None
    interaction_id: Optional[str] = None
    queued_at: Optional[str] = None


@dataclass
class WireMemberInboxSenderCounts:
    """What one sender has with the member now, counted over the rows the
answer shows. Each count is a part: a count of a part that was not read
is `not_observed` with that part's cause, never a zero."""
    delivered_kept: WireMemberInboxCountPart
    from_: WireMemberInboxSender
    queued: WireMemberInboxCountPart
    running: WireMemberInboxCountPart
    waiting: WireMemberInboxCountPart


@dataclass
class AttentionBindingRequest:
    """Wire payload for AttentionBindingRequest."""
    binding_id: str
    namespace: Optional[str] = None
    realm_id: Optional[str] = None


@dataclass
class AttentionBindingResult:
    """Wire payload for AttentionBindingResult."""
    attention: WorkAttentionBinding


@dataclass
class AttentionListRequest:
    """Wire payload for AttentionListRequest."""
    namespace: Optional[str] = None
    realm_id: Optional[str] = None
    status: Optional[WorkAttentionStatus] = None
    target: Optional[WorkAttentionTarget] = None


@dataclass
class AttentionListResult:
    """Wire payload for AttentionListResult."""
    attention: list[WorkAttentionBinding]

    @classmethod
    def from_wire(cls, value: Any) -> "AttentionListResult":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'AttentionListResult')
        return cls(
            attention=[WorkAttentionBinding.from_wire(_item) for _item in _expect_wire_list(_require_wire_field(data, 'attention', 'AttentionListResult'), 'AttentionListResult.attention')],
        )


@dataclass
class AttentionProjectionPolicy:
    """Wire payload for AttentionProjectionPolicy."""
    include_parent_context: Optional[bool] = None
    max_text_chars: Optional[int] = None

    @classmethod
    def from_wire(cls, value: Any) -> "AttentionProjectionPolicy":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'AttentionProjectionPolicy')
        return cls(
            include_parent_context=(_expect_wire_bool(data['include_parent_context'], 'AttentionProjectionPolicy.include_parent_context') if data.get('include_parent_context') is not None else None),
            max_text_chars=(_expect_wire_int(data['max_text_chars'], 'AttentionProjectionPolicy.max_text_chars') if data.get('max_text_chars') is not None else None),
        )


@dataclass
class GoalStatusRequest:
    """Wire payload for GoalStatusRequest."""
    binding_id: str
    namespace: Optional[str] = None
    realm_id: Optional[str] = None


@dataclass
class GoalStatusResult:
    """The goal status with what the attention weighing ledger holds for the
goal's binding: the answer of `workgraph/goal/status`.

On the wire it is the goal status object (`item`, with the item's
targets where one is set, and `attention`) and four more members, under
the schema name `GoalStatusResult`. A service that knows the read always
answers the four, each as a typed answer of its own where there is
nothing to show; one is absent only in an answer from a service that
does not know the read.

In Rust it is what `WorkGraphService::goal_attention_status` answers. The
struct `GoalStatusResult`, which `WorkGraphService::goal_status` answers,
keeps its two members."""
    attention: WorkAttentionBinding
    item: WorkItem
    attention_continuity: Optional[AttentionContinuityView] = None
    attention_start_pass: Optional[AttentionStartPass] = None
    attention_turn_starts: Optional[AttentionTurnStarts] = None
    attention_weighing: Optional[AttentionWeighingView] = None

    @classmethod
    def from_wire(cls, value: Any) -> "GoalStatusResult":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'GoalStatusResult')
        return cls(
            attention=WorkAttentionBinding.from_wire(_require_wire_field(data, 'attention', 'GoalStatusResult')),
            attention_continuity=(parse_attention_continuity_view(data['attention_continuity']) if data.get('attention_continuity') is not None else None),
            attention_start_pass=(parse_attention_start_pass(data['attention_start_pass']) if data.get('attention_start_pass') is not None else None),
            attention_turn_starts=(_expect_wire_str(data['attention_turn_starts'], 'GoalStatusResult.attention_turn_starts') if data.get('attention_turn_starts') is not None else None),
            attention_weighing=(parse_attention_weighing_view(data['attention_weighing']) if data.get('attention_weighing') is not None else None),
            item=WorkItem.from_wire(_require_wire_field(data, 'item', 'GoalStatusResult')),
        )


@dataclass
class ReadyWorkFilter:
    """Request payload for ReadyWorkFilter."""
    cursor: Optional[str] = None
    labels: Optional[list[str]] = None
    limit: Optional[int] = None
    namespace: Optional[str] = None
    realm_id: Optional[str] = None


@dataclass
class WorkAttentionBinding:
    """Wire payload for WorkAttentionBinding."""
    binding_id: str
    created_at: str
    delegated_authority: AttentionDelegatedAuthority
    mode: WorkAttentionMode
    status: WorkAttentionStatus
    target: WorkAttentionTarget
    updated_at: str
    work_ref: WorkItemRef
    machine_state: Optional[dict[str, Any]] = None
    projection_policy: Optional[AttentionProjectionPolicy] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkAttentionBinding":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkAttentionBinding')
        return cls(
            binding_id=_expect_wire_str(_require_wire_field(data, 'binding_id', 'WorkAttentionBinding'), 'WorkAttentionBinding.binding_id'),
            created_at=_expect_wire_str(_require_wire_field(data, 'created_at', 'WorkAttentionBinding'), 'WorkAttentionBinding.created_at'),
            delegated_authority=parse_attention_delegated_authority(_require_wire_field(data, 'delegated_authority', 'WorkAttentionBinding')),
            machine_state=(_expect_wire_object(data['machine_state'], 'WorkAttentionBinding.machine_state') if data.get('machine_state') is not None else None),
            mode=parse_work_attention_mode(_require_wire_field(data, 'mode', 'WorkAttentionBinding')),
            projection_policy=(AttentionProjectionPolicy.from_wire(data['projection_policy']) if data.get('projection_policy') is not None else None),
            status=parse_work_attention_status(_require_wire_field(data, 'status', 'WorkAttentionBinding')),
            target=parse_work_attention_target(_require_wire_field(data, 'target', 'WorkAttentionBinding')),
            updated_at=_expect_wire_str(_require_wire_field(data, 'updated_at', 'WorkAttentionBinding'), 'WorkAttentionBinding.updated_at'),
            work_ref=WorkItemRef.from_wire(_require_wire_field(data, 'work_ref', 'WorkAttentionBinding')),
        )


@dataclass
class WorkGraphEventFilter:
    """Request payload for WorkGraphEventFilter."""
    after_seq: Optional[int] = None
    all_namespaces: Optional[bool] = None
    limit: Optional[int] = None
    namespace: Optional[str] = None
    realm_id: Optional[str] = None


@dataclass
class WorkGraphEventsResponse:
    """Wire payload for WorkGraphEventsResponse."""
    events: list[WorkGraphEvent]
    event_high_water_mark: Optional[int] = None
    next_after_seq: Optional[int] = None
    truncated: Optional[bool] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkGraphEventsResponse":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkGraphEventsResponse')
        return cls(
            event_high_water_mark=(_expect_wire_int(data['event_high_water_mark'], 'WorkGraphEventsResponse.event_high_water_mark') if data.get('event_high_water_mark') is not None else None),
            events=[WorkGraphEvent.from_wire(_item) for _item in _expect_wire_list(_require_wire_field(data, 'events', 'WorkGraphEventsResponse'), 'WorkGraphEventsResponse.events')],
            next_after_seq=(_expect_wire_int(data['next_after_seq'], 'WorkGraphEventsResponse.next_after_seq') if data.get('next_after_seq') is not None else None),
            truncated=(_expect_wire_bool(data['truncated'], 'WorkGraphEventsResponse.truncated') if data.get('truncated') is not None else None),
        )


@dataclass
class WorkGraphFeedPage:
    """One page of the event feed
([`WorkGraphService::events_page_in_feed`](crate::WorkGraphService::events_page_in_feed)):
the members of the event page answer
([`WorkGraphEventsResponse`](crate::WorkGraphEventsResponse)), with each
event as its store recorded it. As JSON it is that answer with `actor`
and `previous_labels` beside the members of each event, so a reader of
the event page answer reads it as that answer."""
    events: list[WorkGraphEventRecord]
    event_high_water_mark: Optional[int] = None
    next_after_seq: Optional[int] = None
    truncated: Optional[bool] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkGraphFeedPage":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkGraphFeedPage')
        return cls(
            event_high_water_mark=(_expect_wire_int(data['event_high_water_mark'], 'WorkGraphFeedPage.event_high_water_mark') if data.get('event_high_water_mark') is not None else None),
            events=[WorkGraphEventRecord.from_wire(_item) for _item in _expect_wire_list(_require_wire_field(data, 'events', 'WorkGraphFeedPage'), 'WorkGraphFeedPage.events')],
            next_after_seq=(_expect_wire_int(data['next_after_seq'], 'WorkGraphFeedPage.next_after_seq') if data.get('next_after_seq') is not None else None),
            truncated=(_expect_wire_bool(data['truncated'], 'WorkGraphFeedPage.truncated') if data.get('truncated') is not None else None),
        )


@dataclass
class WorkGraphIdParams:
    """Parameters identifying a single WorkGraph item by id within an optional
realm/namespace scope (`workgraph/get`)."""
    id: str
    namespace: Optional[str] = None
    realm_id: Optional[str] = None


@dataclass
class WorkGraphItemsResponse:
    """One page of work items: `list` (most recently updated first) or `ready`
(priority, then creation time, then id)."""
    items: list[WorkItem]
    anchor_event_seq: Optional[int] = None
    changed_since_anchor: Optional[bool] = None
    next_cursor: Optional[str] = None
    total_items: Optional[int] = None
    truncated: Optional[bool] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkGraphItemsResponse":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkGraphItemsResponse')
        return cls(
            anchor_event_seq=(_expect_wire_int(data['anchor_event_seq'], 'WorkGraphItemsResponse.anchor_event_seq') if data.get('anchor_event_seq') is not None else None),
            changed_since_anchor=(_expect_wire_bool(data['changed_since_anchor'], 'WorkGraphItemsResponse.changed_since_anchor') if data.get('changed_since_anchor') is not None else None),
            items=[WorkItem.from_wire(_item) for _item in _expect_wire_list(_require_wire_field(data, 'items', 'WorkGraphItemsResponse'), 'WorkGraphItemsResponse.items')],
            next_cursor=(_expect_wire_str(data['next_cursor'], 'WorkGraphItemsResponse.next_cursor') if data.get('next_cursor') is not None else None),
            total_items=(_expect_wire_int(data['total_items'], 'WorkGraphItemsResponse.total_items') if data.get('total_items') is not None else None),
            truncated=(_expect_wire_bool(data['truncated'], 'WorkGraphItemsResponse.truncated') if data.get('truncated') is not None else None),
        )


@dataclass
class WorkGraphSnapshot:
    """Wire payload for WorkGraphSnapshot."""
    all_namespaces: bool
    captured_at: str
    edges: list[WorkEdge]
    items: list[WorkItem]
    ready_item_ids: list[str]
    realm_id: str
    anchor_event_seq: Optional[int] = None
    attention: Optional[list[WorkAttentionBinding]] = None
    changed_since_anchor: Optional[bool] = None
    event_high_water_mark: Optional[int] = None
    namespace: Optional[str] = None
    next_cursor: Optional[str] = None
    total_items: Optional[int] = None
    truncated: Optional[bool] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkGraphSnapshot":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkGraphSnapshot')
        return cls(
            all_namespaces=_expect_wire_bool(_require_wire_field(data, 'all_namespaces', 'WorkGraphSnapshot'), 'WorkGraphSnapshot.all_namespaces'),
            anchor_event_seq=(_expect_wire_int(data['anchor_event_seq'], 'WorkGraphSnapshot.anchor_event_seq') if data.get('anchor_event_seq') is not None else None),
            attention=([WorkAttentionBinding.from_wire(_item) for _item in _expect_wire_list(data['attention'], 'WorkGraphSnapshot.attention')] if data.get('attention') is not None else None),
            captured_at=_expect_wire_str(_require_wire_field(data, 'captured_at', 'WorkGraphSnapshot'), 'WorkGraphSnapshot.captured_at'),
            changed_since_anchor=(_expect_wire_bool(data['changed_since_anchor'], 'WorkGraphSnapshot.changed_since_anchor') if data.get('changed_since_anchor') is not None else None),
            edges=[WorkEdge.from_wire(_item) for _item in _expect_wire_list(_require_wire_field(data, 'edges', 'WorkGraphSnapshot'), 'WorkGraphSnapshot.edges')],
            event_high_water_mark=(_expect_wire_int(data['event_high_water_mark'], 'WorkGraphSnapshot.event_high_water_mark') if data.get('event_high_water_mark') is not None else None),
            items=[WorkItem.from_wire(_item) for _item in _expect_wire_list(_require_wire_field(data, 'items', 'WorkGraphSnapshot'), 'WorkGraphSnapshot.items')],
            namespace=(_expect_wire_str(data['namespace'], 'WorkGraphSnapshot.namespace') if data.get('namespace') is not None else None),
            next_cursor=(_expect_wire_str(data['next_cursor'], 'WorkGraphSnapshot.next_cursor') if data.get('next_cursor') is not None else None),
            ready_item_ids=[_expect_wire_str(_item, 'WorkGraphSnapshot.ready_item_ids[]') for _item in _expect_wire_list(_require_wire_field(data, 'ready_item_ids', 'WorkGraphSnapshot'), 'WorkGraphSnapshot.ready_item_ids')],
            realm_id=_expect_wire_str(_require_wire_field(data, 'realm_id', 'WorkGraphSnapshot'), 'WorkGraphSnapshot.realm_id'),
            total_items=(_expect_wire_int(data['total_items'], 'WorkGraphSnapshot.total_items') if data.get('total_items') is not None else None),
            truncated=(_expect_wire_bool(data['truncated'], 'WorkGraphSnapshot.truncated') if data.get('truncated') is not None else None),
        )


@dataclass
class WorkGraphSnapshotFilter:
    """Request payload for WorkGraphSnapshotFilter."""
    all_namespaces: Optional[bool] = None
    cursor: Optional[str] = None
    include_terminal: Optional[bool] = None
    labels: Optional[list[str]] = None
    limit: Optional[int] = None
    namespace: Optional[str] = None
    realm_id: Optional[str] = None
    statuses: Optional[list[WorkStatus]] = None


@dataclass
class WorkItem:
    """Wire payload for WorkItem."""
    cancelled_child_join_policy: Literal['require_success', 'propagate', 'accept']
    completion_policy: WorkCompletionPolicy
    created_at: str
    failed_child_join_policy: Literal['require_success', 'propagate', 'accept']
    id: str
    machine_state: dict[str, Any]
    namespace: str
    priority: Literal['low', 'medium', 'high']
    realm_id: str
    revision: int
    status: Literal['open', 'in_progress', 'blocked', 'completed', 'cancelled', 'failed']
    title: str
    updated_at: str
    claim: Optional[WorkItemClaim] = None
    description: Optional[str] = None
    due_at: Optional[str] = None
    evidence_refs: Optional[list[WorkEvidenceRef]] = None
    external_refs: Optional[list[WorkItemExternalRef]] = None
    labels: Optional[list[str]] = None
    not_before: Optional[str] = None
    owner: Optional[WorkItemOwner] = None
    snoozed_until: Optional[str] = None
    terminal_at: Optional[str] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkItem":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkItem')
        return cls(
            cancelled_child_join_policy=_expect_wire_enum(_require_wire_field(data, 'cancelled_child_join_policy', 'WorkItem'), ('require_success', 'propagate', 'accept',), 'WorkItem.cancelled_child_join_policy'),
            claim=(WorkItemClaim.from_wire(data['claim']) if data.get('claim') is not None else None),
            completion_policy=parse_work_completion_policy(_require_wire_field(data, 'completion_policy', 'WorkItem')),
            created_at=_expect_wire_str(_require_wire_field(data, 'created_at', 'WorkItem'), 'WorkItem.created_at'),
            description=(_expect_wire_str(data['description'], 'WorkItem.description') if data.get('description') is not None else None),
            due_at=(_expect_wire_str(data['due_at'], 'WorkItem.due_at') if data.get('due_at') is not None else None),
            evidence_refs=([WorkEvidenceRef.from_wire(_item) for _item in _expect_wire_list(data['evidence_refs'], 'WorkItem.evidence_refs')] if data.get('evidence_refs') is not None else None),
            external_refs=([WorkItemExternalRef.from_wire(_item) for _item in _expect_wire_list(data['external_refs'], 'WorkItem.external_refs')] if data.get('external_refs') is not None else None),
            failed_child_join_policy=_expect_wire_enum(_require_wire_field(data, 'failed_child_join_policy', 'WorkItem'), ('require_success', 'propagate', 'accept',), 'WorkItem.failed_child_join_policy'),
            id=_expect_wire_str(_require_wire_field(data, 'id', 'WorkItem'), 'WorkItem.id'),
            labels=([_expect_wire_str(_item, 'WorkItem.labels[]') for _item in _expect_wire_list(data['labels'], 'WorkItem.labels')] if data.get('labels') is not None else None),
            machine_state=_expect_wire_object(_require_wire_field(data, 'machine_state', 'WorkItem'), 'WorkItem.machine_state'),
            namespace=_expect_wire_str(_require_wire_field(data, 'namespace', 'WorkItem'), 'WorkItem.namespace'),
            not_before=(_expect_wire_str(data['not_before'], 'WorkItem.not_before') if data.get('not_before') is not None else None),
            owner=(WorkItemOwner.from_wire(data['owner']) if data.get('owner') is not None else None),
            priority=_expect_wire_enum(_require_wire_field(data, 'priority', 'WorkItem'), ('low', 'medium', 'high',), 'WorkItem.priority'),
            realm_id=_expect_wire_str(_require_wire_field(data, 'realm_id', 'WorkItem'), 'WorkItem.realm_id'),
            revision=_expect_wire_int(_require_wire_field(data, 'revision', 'WorkItem'), 'WorkItem.revision'),
            snoozed_until=(_expect_wire_str(data['snoozed_until'], 'WorkItem.snoozed_until') if data.get('snoozed_until') is not None else None),
            status=_expect_wire_enum(_require_wire_field(data, 'status', 'WorkItem'), ('open', 'in_progress', 'blocked', 'completed', 'cancelled', 'failed',), 'WorkItem.status'),
            terminal_at=(_expect_wire_str(data['terminal_at'], 'WorkItem.terminal_at') if data.get('terminal_at') is not None else None),
            title=_expect_wire_str(_require_wire_field(data, 'title', 'WorkItem'), 'WorkItem.title'),
            updated_at=_expect_wire_str(_require_wire_field(data, 'updated_at', 'WorkItem'), 'WorkItem.updated_at'),
        )


@dataclass
class WorkItemFilter:
    """Request payload for WorkItemFilter."""
    all_namespaces: Optional[bool] = None
    cursor: Optional[str] = None
    include_terminal: Optional[bool] = None
    labels: Optional[list[str]] = None
    limit: Optional[int] = None
    namespace: Optional[str] = None
    realm_id: Optional[str] = None
    statuses: Optional[list[WorkStatus]] = None


@dataclass
class WorkItemRef:
    """Wire payload for WorkItemRef."""
    item_id: str
    namespace: str
    realm_id: str

    @classmethod
    def from_wire(cls, value: Any) -> "WorkItemRef":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkItemRef')
        return cls(
            item_id=_expect_wire_str(_require_wire_field(data, 'item_id', 'WorkItemRef'), 'WorkItemRef.item_id'),
            namespace=_expect_wire_str(_require_wire_field(data, 'namespace', 'WorkItemRef'), 'WorkItemRef.namespace'),
            realm_id=_expect_wire_str(_require_wire_field(data, 'realm_id', 'WorkItemRef'), 'WorkItemRef.realm_id'),
        )


@dataclass
class WorkItemView:
    """A work item with its targets: what a surface answers with, and what a
reader of a target asks for. On the wire it is one object: the released
item members and, beside them, each target that is set."""
    cancelled_child_join_policy: Literal['require_success', 'propagate', 'accept']
    completion_policy: WorkCompletionPolicy
    created_at: str
    failed_child_join_policy: Literal['require_success', 'propagate', 'accept']
    id: str
    machine_state: dict[str, Any]
    namespace: str
    priority: Literal['low', 'medium', 'high']
    realm_id: str
    revision: int
    status: Literal['open', 'in_progress', 'blocked', 'completed', 'cancelled', 'failed']
    title: str
    updated_at: str
    claim: Optional[WorkItemClaim] = None
    description: Optional[str] = None
    due_at: Optional[str] = None
    evidence_refs: Optional[list[WorkEvidenceRef]] = None
    external_refs: Optional[list[WorkItemExternalRef]] = None
    finish_by: Optional[str] = None
    labels: Optional[list[str]] = None
    not_before: Optional[str] = None
    owner: Optional[WorkItemOwner] = None
    snoozed_until: Optional[str] = None
    terminal_at: Optional[str] = None
    wait_note: Optional[WorkWaitNote] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkItemView":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkItemView')
        return cls(
            cancelled_child_join_policy=_expect_wire_enum(_require_wire_field(data, 'cancelled_child_join_policy', 'WorkItemView'), ('require_success', 'propagate', 'accept',), 'WorkItemView.cancelled_child_join_policy'),
            claim=(WorkItemClaim.from_wire(data['claim']) if data.get('claim') is not None else None),
            completion_policy=parse_work_completion_policy(_require_wire_field(data, 'completion_policy', 'WorkItemView')),
            created_at=_expect_wire_str(_require_wire_field(data, 'created_at', 'WorkItemView'), 'WorkItemView.created_at'),
            description=(_expect_wire_str(data['description'], 'WorkItemView.description') if data.get('description') is not None else None),
            due_at=(_expect_wire_str(data['due_at'], 'WorkItemView.due_at') if data.get('due_at') is not None else None),
            evidence_refs=([WorkEvidenceRef.from_wire(_item) for _item in _expect_wire_list(data['evidence_refs'], 'WorkItemView.evidence_refs')] if data.get('evidence_refs') is not None else None),
            external_refs=([WorkItemExternalRef.from_wire(_item) for _item in _expect_wire_list(data['external_refs'], 'WorkItemView.external_refs')] if data.get('external_refs') is not None else None),
            failed_child_join_policy=_expect_wire_enum(_require_wire_field(data, 'failed_child_join_policy', 'WorkItemView'), ('require_success', 'propagate', 'accept',), 'WorkItemView.failed_child_join_policy'),
            finish_by=(_expect_wire_str(data['finish_by'], 'WorkItemView.finish_by') if data.get('finish_by') is not None else None),
            id=_expect_wire_str(_require_wire_field(data, 'id', 'WorkItemView'), 'WorkItemView.id'),
            labels=([_expect_wire_str(_item, 'WorkItemView.labels[]') for _item in _expect_wire_list(data['labels'], 'WorkItemView.labels')] if data.get('labels') is not None else None),
            machine_state=_expect_wire_object(_require_wire_field(data, 'machine_state', 'WorkItemView'), 'WorkItemView.machine_state'),
            namespace=_expect_wire_str(_require_wire_field(data, 'namespace', 'WorkItemView'), 'WorkItemView.namespace'),
            not_before=(_expect_wire_str(data['not_before'], 'WorkItemView.not_before') if data.get('not_before') is not None else None),
            owner=(WorkItemOwner.from_wire(data['owner']) if data.get('owner') is not None else None),
            priority=_expect_wire_enum(_require_wire_field(data, 'priority', 'WorkItemView'), ('low', 'medium', 'high',), 'WorkItemView.priority'),
            realm_id=_expect_wire_str(_require_wire_field(data, 'realm_id', 'WorkItemView'), 'WorkItemView.realm_id'),
            revision=_expect_wire_int(_require_wire_field(data, 'revision', 'WorkItemView'), 'WorkItemView.revision'),
            snoozed_until=(_expect_wire_str(data['snoozed_until'], 'WorkItemView.snoozed_until') if data.get('snoozed_until') is not None else None),
            status=_expect_wire_enum(_require_wire_field(data, 'status', 'WorkItemView'), ('open', 'in_progress', 'blocked', 'completed', 'cancelled', 'failed',), 'WorkItemView.status'),
            terminal_at=(_expect_wire_str(data['terminal_at'], 'WorkItemView.terminal_at') if data.get('terminal_at') is not None else None),
            title=_expect_wire_str(_require_wire_field(data, 'title', 'WorkItemView'), 'WorkItemView.title'),
            updated_at=_expect_wire_str(_require_wire_field(data, 'updated_at', 'WorkItemView'), 'WorkItemView.updated_at'),
            wait_note=(WorkWaitNote.from_wire(data['wait_note']) if data.get('wait_note') is not None else None),
        )


@dataclass
class WorkWaitNote:
    """Operator instructions retained with an item. Neither field changes
eligibility, proves progress or schedules an automatic wake."""
    reason: str
    resume_when: str

    @classmethod
    def from_wire(cls, value: Any) -> "WorkWaitNote":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkWaitNote')
        return cls(
            reason=_expect_wire_str(_require_wire_field(data, 'reason', 'WorkWaitNote'), 'WorkWaitNote.reason'),
            resume_when=_expect_wire_str(_require_wire_field(data, 'resume_when', 'WorkWaitNote'), 'WorkWaitNote.resume_when'),
        )


@dataclass
class WorkOrderErrorData:
    """The `data` of a JSON-RPC error that refuses a work order call: the
refusal as a caller may see it, whose `code` is the stable error code
string."""
    work_order_refusal: WireWorkOrderRefusal


@dataclass
class WorkOrderFilter:
    """Selects orders for a read.

A read grants nothing and writes nothing. Like every request shape it
holds no seat and no declaration generation: `mine` selects by the BOUND
ACTOR'S own party, which the service takes from the actor and compares
seat included, so `mine` = acceptor with `states` = offered is "what is
pending for me" and never lists an order of an earlier seat of the same
name. `acceptor` and `offerer` select by designation, whatever seat the
record pinned.

Start from [`WorkOrderFilter::default`]."""
    acceptor: Optional[WorkOrderDesignation] = None
    counterpart_order: Optional[str] = None
    cursor: Optional[str] = None
    exchange: Optional[WorkExchangeId] = None
    item_id: Optional[str] = None
    limit: Optional[int] = None
    mine: Optional[WorkOrderRole] = None
    namespace: Optional[str] = None
    offerer: Optional[WorkOrderDesignation] = None
    parent_item_id: Optional[str] = None
    realm_id: Optional[str] = None
    states: Optional[list[WorkOrderState]] = None


@dataclass
class WorkOrderIdParams:
    """Parameters of `workgraph/orders/get`: the order to read.

The request names no party: the read is made for the party the host
bound on the server's WorkGraph service, in that service's own scope."""
    order_id: str


@dataclass
class WorkOrderRead:
    """What a party reads of an order: the order's own fields, made for one
reader.

The fields are the record's ([`WorkOrder`]), by the same names and with
the same wire form, with two differences: `decisions` holds the key and
digest of an input only where the reader made it, and `standing` says
how the order stood when it was read. One member is no field of the
record: `carried`, what the host answered the offerer of an order sent
to the other side of an exchange. A read made for an observer of an
exchange differs in more: its parties, subject, terms, closure and
decisions are cut down to what the other side of the exchange is told
([`WorkOrderObservation`])."""
    acceptor: WorkOrderParty
    created_at: str
    id: str
    kind: WorkOrderKind
    namespace: str
    offerer: WorkOrderParty
    protocol: int
    realm_id: str
    standing: WorkOrderStanding
    state: WorkOrderState
    subject: dict[str, dict[str, Any]] | dict[str, ProposedWorkItem]
    updated_at: str
    version: int
    carried: Optional[WorkOrderCarried] = None
    closure: Optional[dict[str, Any]] = None
    counterpart_order: Optional[str] = None
    decisions: Optional[list[dict[str, Any]]] = None
    files_unavailable: Optional[bool] = None
    parent: Optional[dict[str, Any]] = None
    superseded_by: Optional[str] = None
    supersedes: Optional[str] = None
    terminal_at: Optional[str] = None
    terms: Optional[dict[str, Any]] = None


@dataclass
class WorkOrdersResult:
    """Result envelope of `workgraph/orders/list`: one page of the reader's
orders, newest first, each as that reader may have it."""
    orders: list[WorkOrderRead]
    next_cursor: Optional[str] = None


@dataclass
class WorkRegisterCitation:
    """A point-in-time citation of the exact operator words. An instruction
does not identify the original speaker. Neither the proposer nor the
deciding party can be substituted for that person. This grants nothing."""
    approval: WorkRuling
    body_bytes: int
    content_sha256: str
    key: str
    namespace: str
    original_speaker: str
    proposed_by: WorkActorRecord
    revision: str
    session_id: str
    words: str


@dataclass
class WorkRegisterCiteParams:
    """Check one specific ruling against its work, topic and operator slot.
The host alone identifies the authenticated reader and source session."""
    key: str
    namespace: str
    proposal_id: WorkProposalId
    responsibility_id: WorkResponsibilityId
    ruling_id: WorkRulingId
    topic: WorkDecisionTopic
    work_id: str


@dataclass
class WorkRegisterErrorData:
    """The `data` of a JSON-RPC error that refuses a register call: the
refusal as a caller may see it, whose `code` is the stable error code
string."""
    work_register_refusal: WireWorkRegisterRefusal


@dataclass
class WorkRegisterInputParams:
    """A keyed input for the authenticated party the host has bound. Retry
with the same key and input to recover the original receipt."""
    input: WorkRegisterInput
    input_key: WorkAdmissionKey


@dataclass
class WorkRegisterReadParams:
    """Parameters of `workgraph/register/read`: the responsibility to read, by
its id or by the work item it stands for. Exactly one of the two is
given.

The request names no party: the read is made for the party the host
bound on the server's register service, in that service's own scope."""
    responsibility_id: Optional[WorkResponsibilityId] = None
    work_id: Optional[str] = None


@dataclass
class WorkRegisterReadback:
    """What a party that takes part in a responsibility reads of it: the whole
of what stands, from the register alone.

A member that took the responsibility over reads exactly this: who took
part, what was delegated, every operative ruling with its exceptions,
and every superseded ruling with the one that replaced it."""
    reader_role: WorkRegisterRole
    responsibility: WorkResponsibility
    delegated: Optional[list[WorkDelegationRead]] = None
    deleted: Optional[list[WorkRulingRead]] = None
    lapsed: Optional[list[WorkRulingRead]] = None
    operative: Optional[list[WorkRulingRead]] = None
    proposals: Optional[list[WorkProposal]] = None
    revoked: Optional[list[WorkRulingRead]] = None
    spent: Optional[list[WorkRulingRead]] = None
    superseded: Optional[list[WorkRulingRead]] = None


@dataclass
class WorkWaitStatusPage:
    """The answer of a status read: the waits, newest first.

Without a `wait_id` the read lists the waits that are still waiting and
the waits that owe a wake. A wait that ended and owes nothing (its wakes
were delivered or ended) is not in that list; it is read by its id."""
    waits: list[WorkWaitStatusRow]
    truncated: Optional[bool] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkWaitStatusPage":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkWaitStatusPage')
        return cls(
            truncated=(_expect_wire_bool(data['truncated'], 'WorkWaitStatusPage.truncated') if data.get('truncated') is not None else None),
            waits=[WorkWaitStatusRow.from_wire(_item) for _item in _expect_wire_list(_require_wire_field(data, 'waits', 'WorkWaitStatusPage'), 'WorkWaitStatusPage.waits')],
        )


@dataclass
class WorkWaitStatusRequest:
    """Which waits a status read answers.

`waiter` names whose waits are read. A host that serves the read to an
agent binds it to the calling session (or the calling member's owner
key) and never takes it from the agent; a host or an operator reading a
whole scope leaves it out."""
    item_id: Optional[str] = None
    limit: Optional[int] = None
    namespace: Optional[str] = None
    owed_only: Optional[bool] = None
    realm_id: Optional[str] = None
    wait_id: Optional[str] = None
    waiter: Optional[GoalAttentionTarget] = None


@dataclass
class WorkWaitStatusRow:
    """One wait as the status read shows it: what it waits for and until when,
how it stands, and how each of its two possible wakes stands
([`WorkWaitWakeState`]: `not_owed`, `owed`, `delivered`, `undeliverable`,
`owner_not_found`)."""
    created_at: str
    deadline_at: str
    item_id: str
    owner_wake: WorkWaitWakeState
    state: WorkWaitState
    until: WorkWaitCondition
    wait_id: str
    waiter_wake: WorkWaitWakeState
    ended_at: Optional[str] = None
    ended_by: Optional[WorkWaitEndedBy] = None
    evidence_count_at_open: Optional[int] = None
    on: Optional[WorkWaitOn] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkWaitStatusRow":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkWaitStatusRow')
        return cls(
            created_at=_expect_wire_str(_require_wire_field(data, 'created_at', 'WorkWaitStatusRow'), 'WorkWaitStatusRow.created_at'),
            deadline_at=_expect_wire_str(_require_wire_field(data, 'deadline_at', 'WorkWaitStatusRow'), 'WorkWaitStatusRow.deadline_at'),
            ended_at=(_expect_wire_str(data['ended_at'], 'WorkWaitStatusRow.ended_at') if data.get('ended_at') is not None else None),
            ended_by=(parse_work_wait_ended_by(data['ended_by']) if data.get('ended_by') is not None else None),
            evidence_count_at_open=(_expect_wire_int(data['evidence_count_at_open'], 'WorkWaitStatusRow.evidence_count_at_open') if data.get('evidence_count_at_open') is not None else None),
            item_id=_expect_wire_str(_require_wire_field(data, 'item_id', 'WorkWaitStatusRow'), 'WorkWaitStatusRow.item_id'),
            on=(parse_work_wait_on(data['on']) if data.get('on') is not None else None),
            owner_wake=parse_work_wait_wake_state(_require_wire_field(data, 'owner_wake', 'WorkWaitStatusRow')),
            state=parse_work_wait_state(_require_wire_field(data, 'state', 'WorkWaitStatusRow')),
            until=parse_work_wait_condition(_require_wire_field(data, 'until', 'WorkWaitStatusRow')),
            wait_id=_expect_wire_str(_require_wire_field(data, 'wait_id', 'WorkWaitStatusRow'), 'WorkWaitStatusRow.wait_id'),
            waiter_wake=parse_work_wait_wake_state(_require_wire_field(data, 'waiter_wake', 'WorkWaitStatusRow')),
        )


@dataclass
class AttentionReconciliationView:
    """The receipt of one reconciliation of a binding's record: the attributed
act that took the record out of an attempt nobody could account for and
left it baselined, or that acknowledged an incomplete end. It is the
ledger's own receipt for this binding. A receipt says who acted and on
what; it never says what an ended run did, or that its effects are
known or safe."""
    acknowledged_incomplete_end_starts: int
    at: str
    item_revision: int
    kept_marked_item_revision: int
    principal: str
    reason: str
    reconciled_from: AttentionWeighingRecordValue
    starts: int

    @classmethod
    def from_wire(cls, value: Any) -> "AttentionReconciliationView":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'AttentionReconciliationView')
        return cls(
            acknowledged_incomplete_end_starts=_expect_wire_int(_require_wire_field(data, 'acknowledged_incomplete_end_starts', 'AttentionReconciliationView'), 'AttentionReconciliationView.acknowledged_incomplete_end_starts'),
            at=_expect_wire_str(_require_wire_field(data, 'at', 'AttentionReconciliationView'), 'AttentionReconciliationView.at'),
            item_revision=_expect_wire_int(_require_wire_field(data, 'item_revision', 'AttentionReconciliationView'), 'AttentionReconciliationView.item_revision'),
            kept_marked_item_revision=_expect_wire_int(_require_wire_field(data, 'kept_marked_item_revision', 'AttentionReconciliationView'), 'AttentionReconciliationView.kept_marked_item_revision'),
            principal=_expect_wire_str(_require_wire_field(data, 'principal', 'AttentionReconciliationView'), 'AttentionReconciliationView.principal'),
            reason=_expect_wire_str(_require_wire_field(data, 'reason', 'AttentionReconciliationView'), 'AttentionReconciliationView.reason'),
            reconciled_from=_expect_wire_str(_require_wire_field(data, 'reconciled_from', 'AttentionReconciliationView'), 'AttentionReconciliationView.reconciled_from'),
            starts=_expect_wire_int(_require_wire_field(data, 'starts', 'AttentionReconciliationView'), 'AttentionReconciliationView.starts'),
        )


@dataclass
class ProposedWorkItem:
    """The item an assign offer proposes.

It is content only. No item exists for it until the offer is accepted:
an offer that is declined, withdrawn, superseded or runs out leaves
nothing behind in the graph.

Build one with [`ProposedWorkItem::new`]."""
    title: str
    description: Optional[str] = None


@dataclass
class WorkActorRecord:
    """What a record keeps of the actor that made a decision.

Provenance only: it grants nothing, and no constructor turns it back into
a [`WorkActor`]."""
    party: WorkOrderParty
    source: WorkActorSource


@dataclass
class WorkAdmission:
    """The exact identity of one keyed admission: its key and the canonical digest
of the complete scope-resolved creation request.

[`crate::WorkGraphService::admission_identity`] computes it without touching
the store, and a [`crate::WorkGraphAdmissionFence`] receives it so the host
can bind its current authority to this exact admission. Holding it grants no
creation, replay or namespace permission."""
    key: WorkAdmissionKey
    request_digest: str


@dataclass
class WorkDeciderBinding:
    """The authorized scoped decider of a responsibility."""
    at: str
    bound_by: WorkActorRecord
    grant: WorkDecisionGrant
    party: WorkOrderParty
    scope: WorkDecisionScope


@dataclass
class WorkDecisionIdentity:
    """A host's qualified decision maker. An identity identifies a person
only. It grants neither a role nor access to a private original."""
    principal: PrincipalRef


@dataclass
class WorkDecisionTerms:
    """Host-owned, operative terms. The earliest deadline ends applicability.
Ratification requires a fresh ruling with its own held grant."""
    authority: WorkDecisionAuthority
    duration: WorkDecisionDuration
    subject: WorkDecisionSubject
    expires_at: Optional[str] = None
    review_at: Optional[str] = None


@dataclass
class WorkDecisionGrant:
    """The grant a decision right rests on, with its source. Only a host
answer produces one ([`WorkDecisionGrantAnswer::Granted`]); no request
carries it."""
    reference: WorkGrantRef
    source: WorkGrantSource


@dataclass
class WorkDecisionInterpretation:
    """A participant's reading of a proposal. The answer records who supplied
this interpretation. It confers no authority and decides nothing."""
    certainty: WorkDecisionCertainty
    context: str
    duration: WorkDecisionDuration
    quote: str
    strength: WorkDecisionStrength


@dataclass
class WorkDelegationRead:
    """A piece of work delegated under a responsibility."""
    responsibility: WorkResponsibilityId
    responsible: WorkOrderParty
    work: str


@dataclass
class WorkEdge:
    """Wire payload for WorkEdge."""
    created_at: str
    from_id: str
    kind: WorkEdgeKind
    namespace: str
    realm_id: str
    to_id: str

    @classmethod
    def from_wire(cls, value: Any) -> "WorkEdge":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkEdge')
        return cls(
            created_at=_expect_wire_str(_require_wire_field(data, 'created_at', 'WorkEdge'), 'WorkEdge.created_at'),
            from_id=_expect_wire_str(_require_wire_field(data, 'from_id', 'WorkEdge'), 'WorkEdge.from_id'),
            kind=parse_work_edge_kind(_require_wire_field(data, 'kind', 'WorkEdge')),
            namespace=_expect_wire_str(_require_wire_field(data, 'namespace', 'WorkEdge'), 'WorkEdge.namespace'),
            realm_id=_expect_wire_str(_require_wire_field(data, 'realm_id', 'WorkEdge'), 'WorkEdge.realm_id'),
            to_id=_expect_wire_str(_require_wire_field(data, 'to_id', 'WorkEdge'), 'WorkEdge.to_id'),
        )


@dataclass
class WorkEvidenceRef:
    """A typed pointer to evidence for a work item. Evidence is append-only:
nothing edits or removes a ref, and a later ref can withdraw earlier ones
by listing their ids in `withdraws`."""
    id: str
    kind: str
    confirmation_kind: Optional[WorkEvidenceKind] = None
    confirming_owner_key: Optional[WorkOwnerKey] = None
    execution_binding_id: Optional[str] = None
    label: Optional[str] = None
    summary: Optional[str] = None
    withdraws: Optional[list[str]] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkEvidenceRef":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkEvidenceRef')
        return cls(
            confirmation_kind=(parse_work_evidence_kind(data['confirmation_kind']) if data.get('confirmation_kind') is not None else None),
            confirming_owner_key=(WorkOwnerKey.from_wire(data['confirming_owner_key']) if data.get('confirming_owner_key') is not None else None),
            execution_binding_id=(_expect_wire_str(data['execution_binding_id'], 'WorkEvidenceRef.execution_binding_id') if data.get('execution_binding_id') is not None else None),
            id=_expect_wire_str(_require_wire_field(data, 'id', 'WorkEvidenceRef'), 'WorkEvidenceRef.id'),
            kind=_expect_wire_str(_require_wire_field(data, 'kind', 'WorkEvidenceRef'), 'WorkEvidenceRef.kind'),
            label=(_expect_wire_str(data['label'], 'WorkEvidenceRef.label') if data.get('label') is not None else None),
            summary=(_expect_wire_str(data['summary'], 'WorkEvidenceRef.summary') if data.get('summary') is not None else None),
            withdraws=([_expect_wire_str(_item, 'WorkEvidenceRef.withdraws[]') for _item in _expect_wire_list(data['withdraws'], 'WorkEvidenceRef.withdraws')] if data.get('withdraws') is not None else None),
        )


@dataclass
class WorkGraphEvent:
    """Wire payload for WorkGraphEvent."""
    at: str
    kind: WorkGraphEventKind
    namespace: str
    realm_id: str
    facts: Optional[list[Any]] = None
    item_id: Optional[str] = None
    payload: Optional[Any] = None
    seq: Optional[int] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkGraphEvent":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkGraphEvent')
        return cls(
            at=_expect_wire_str(_require_wire_field(data, 'at', 'WorkGraphEvent'), 'WorkGraphEvent.at'),
            facts=(list(_expect_wire_list(data['facts'], 'WorkGraphEvent.facts')) if data.get('facts') is not None else None),
            item_id=(_expect_wire_str(data['item_id'], 'WorkGraphEvent.item_id') if data.get('item_id') is not None else None),
            kind=parse_work_graph_event_kind(_require_wire_field(data, 'kind', 'WorkGraphEvent')),
            namespace=_expect_wire_str(_require_wire_field(data, 'namespace', 'WorkGraphEvent'), 'WorkGraphEvent.namespace'),
            payload=data.get('payload'),
            realm_id=_expect_wire_str(_require_wire_field(data, 'realm_id', 'WorkGraphEvent'), 'WorkGraphEvent.realm_id'),
            seq=(_expect_wire_int(data['seq'], 'WorkGraphEvent.seq') if data.get('seq') is not None else None),
        )


@dataclass
class WorkGraphEventRecord:
    """One event of the ledger as its store recorded it: the event itself, the
host's key of the caller whose call wrote it, and the labels its item
carried before it when the event changed them.

[`WorkGraphEvent`] is the event; the two facts beside it are recorded by a
store that has an attributed face
([`WorkGraphStore::attributed`](crate::WorkGraphStore::attributed)), in
the mutation that appends the event. As JSON a record is the event's own
object with `actor` and `previous_labels` beside the event's members,
each left out when it is not recorded."""
    at: str
    kind: WorkGraphEventKind
    namespace: str
    realm_id: str
    actor: Optional[WorkOwnerKey] = None
    facts: Optional[list[Any]] = None
    item_id: Optional[str] = None
    payload: Optional[Any] = None
    previous_labels: Optional[list[str]] = None
    seq: Optional[int] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkGraphEventRecord":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkGraphEventRecord')
        return cls(
            actor=(WorkOwnerKey.from_wire(data['actor']) if data.get('actor') is not None else None),
            at=_expect_wire_str(_require_wire_field(data, 'at', 'WorkGraphEventRecord'), 'WorkGraphEventRecord.at'),
            facts=(list(_expect_wire_list(data['facts'], 'WorkGraphEventRecord.facts')) if data.get('facts') is not None else None),
            item_id=(_expect_wire_str(data['item_id'], 'WorkGraphEventRecord.item_id') if data.get('item_id') is not None else None),
            kind=parse_work_graph_event_kind(_require_wire_field(data, 'kind', 'WorkGraphEventRecord')),
            namespace=_expect_wire_str(_require_wire_field(data, 'namespace', 'WorkGraphEventRecord'), 'WorkGraphEventRecord.namespace'),
            payload=data.get('payload'),
            previous_labels=([_expect_wire_str(_item, 'WorkGraphEventRecord.previous_labels[]') for _item in _expect_wire_list(data['previous_labels'], 'WorkGraphEventRecord.previous_labels')] if data.get('previous_labels') is not None else None),
            realm_id=_expect_wire_str(_require_wire_field(data, 'realm_id', 'WorkGraphEventRecord'), 'WorkGraphEventRecord.realm_id'),
            seq=(_expect_wire_int(data['seq'], 'WorkGraphEventRecord.seq') if data.get('seq') is not None else None),
        )


@dataclass
class WorkMemberSeat:
    """The seat a local mob member is pinned to: one incarnation of the member
inside one incarnation of its mob.

Both values are minted by the mob runtime and set by the host on the
member's build; neither is ever taken from a request. `mob_incarnation`
changes when the mob is created again under the same id.
`member_generation` is the member's own incarnation counter within that
mob incarnation: a restart and a wake keep it, as does the replacement of
a placed member's carrier binding on its host; a reset or respawn of the
member, and a later member spawned under the same name, get the next one,
and no value repeats within a mob incarnation.

Two seats of the same owner key are different parties: a member of the
same name in another seat is neither the intended acceptor of an order
pinned to this one nor its holder."""
    member_generation: int
    mob_incarnation: str


@dataclass
class WorkOwnerKey:
    """Wire payload for WorkOwnerKey."""
    id: str
    kind: WorkOwnerKind

    @classmethod
    def from_wire(cls, value: Any) -> "WorkOwnerKey":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkOwnerKey')
        return cls(
            id=_expect_wire_str(_require_wire_field(data, 'id', 'WorkOwnerKey'), 'WorkOwnerKey.id'),
            kind=parse_work_owner_kind(_require_wire_field(data, 'kind', 'WorkOwnerKey')),
        )


@dataclass
class WorkParticipant:
    """A consulted or informed participant of a responsibility."""
    at: str
    named_by: WorkActorRecord
    party: WorkOrderParty
    role: WorkParticipantRole


@dataclass
class WorkProposal:
    """A question put to the decider of a responsibility."""
    affects: list[str]
    created_at: str
    id: WorkProposalId
    proposer: WorkActorRecord
    proposer_role: WorkRegisterRole
    question: str
    responsibility: WorkResponsibilityId
    scope: WorkDecisionScope
    state: WorkProposalState
    answers: Optional[list[WorkProposalAnswer]] = None
    ruling: Optional[WorkRulingId] = None


@dataclass
class WorkProposalAnswer:
    """What a participant said about a proposal. It tells; it decides nothing."""
    at: str
    by: WorkActorRecord
    role: WorkRegisterRole
    text: str
    interpretation: Optional[WorkDecisionInterpretation] = None


@dataclass
class WorkRegisterReceipt:
    """What a committed register input wrote."""
    at: str
    identity: WorkAdmission
    responsibility_id: WorkResponsibilityId
    responsibility_version: int
    step: WorkRegisterStep
    child_id: Optional[WorkResponsibilityId] = None
    proposal_id: Optional[WorkProposalId] = None
    ruling_id: Optional[WorkRulingId] = None
    supersedes: Optional[WorkRulingId] = None


@dataclass
class WorkResponsibility:
    """Who answers for one piece of work, and who else takes part."""
    created_at: str
    id: WorkResponsibilityId
    namespace: str
    realm_id: str
    responsible: WorkOrderParty
    state: WorkResponsibilityState
    updated_at: str
    version: int
    work: str
    decider: Optional[WorkDeciderBinding] = None
    delegated_by: Optional[WorkActorRecord] = None
    parent: Optional[WorkResponsibilityId] = None
    participants: Optional[list[WorkParticipant]] = None
    predecessors: Optional[list[WorkResponsibilityTenure]] = None


@dataclass
class WorkResponsibilityTenure:
    """An earlier responsible party of a responsibility."""
    party: WorkOrderParty
    until: str
    succession_generation: Optional[int] = None


@dataclass
class WorkRuling:
    """The decider's verdict on one proposal."""
    affects: list[str]
    decider: WorkActorRecord
    grant: WorkDecisionGrant
    id: WorkRulingId
    proposal: WorkProposalId
    responsibility: WorkResponsibilityId
    ruled_at: str
    scope: WorkDecisionScope
    state: WorkRulingState
    statement: str
    verdict: WorkVerdict
    deletion: Optional[WorkRulingRevocation] = None
    exceptions: Optional[list[WorkRulingException]] = None
    reason: Optional[str] = None
    revocation: Optional[WorkRulingRevocation] = None
    spend: Optional[WorkRulingSpend] = None
    superseded_by: Optional[WorkRulingId] = None
    supersedes: Optional[WorkRulingId] = None


@dataclass
class WorkRulingException:
    """Something a ruling does not cover, stated by its decider."""
    text: str
    work: Optional[str] = None


@dataclass
class WorkRulingRead:
    """A ruling as a reader of one responsibility finds it."""
    ruling: WorkRuling
    inherited_from: Optional[WorkResponsibilityId] = None


@dataclass
class WorkRulingRevocation:
    """Revocation of a ruling, separate from the original decision."""
    actor: WorkActorRecord
    at: str
    grant: WorkDecisionGrant
    reason: str
    responsibility_version: int


@dataclass
class WorkRulingSpend:
    """The single recorded use of a one-time approval."""
    action_id: str
    actor: WorkActorRecord
    at: str
    grant: WorkDecisionGrant
    responsibility_version: int


@dataclass
class WorkItemClaim:
    """Promoted inline object type WorkItemClaim."""
    claimed_at: str
    owner: WorkItemOwner
    expiry_observed_at: Optional[str] = None
    lease_expires_at: Optional[str] = None
    claim_revision: Optional[int] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkItemClaim":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkItemClaim')
        return cls(
            claim_revision=(_expect_wire_int(data['claim_revision'], 'WorkItemClaim.claim_revision') if data.get('claim_revision') is not None else None),
            claimed_at=_expect_wire_str(_require_wire_field(data, 'claimed_at', 'WorkItemClaim'), 'WorkItemClaim.claimed_at'),
            expiry_observed_at=(_expect_wire_str(data['expiry_observed_at'], 'WorkItemClaim.expiry_observed_at') if data.get('expiry_observed_at') is not None else None),
            lease_expires_at=(_expect_wire_str(data['lease_expires_at'], 'WorkItemClaim.lease_expires_at') if data.get('lease_expires_at') is not None else None),
            owner=WorkItemOwner.from_wire(_require_wire_field(data, 'owner', 'WorkItemClaim')),
        )


@dataclass
class WorkItemExternalRef:
    """Promoted inline object type WorkItemExternalRef."""
    id: str
    kind: str
    url: Optional[str] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkItemExternalRef":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkItemExternalRef')
        return cls(
            id=_expect_wire_str(_require_wire_field(data, 'id', 'WorkItemExternalRef'), 'WorkItemExternalRef.id'),
            kind=_expect_wire_str(_require_wire_field(data, 'kind', 'WorkItemExternalRef'), 'WorkItemExternalRef.kind'),
            url=(_expect_wire_str(data['url'], 'WorkItemExternalRef.url') if data.get('url') is not None else None),
        )


@dataclass
class WorkItemOwner:
    """Promoted inline object type WorkItemOwner."""
    key: WorkOwnerKey
    display_name: Optional[str] = None

    @classmethod
    def from_wire(cls, value: Any) -> "WorkItemOwner":
        """Fail-closed wire parser (K21): raises MeerkatError
        (INVALID_RESPONSE) on missing or mistyped fields.
        """
        data = _expect_wire_object(value, 'WorkItemOwner')
        return cls(
            display_name=(_expect_wire_str(data['display_name'], 'WorkItemOwner.display_name') if data.get('display_name') is not None else None),
            key=WorkOwnerKey.from_wire(_require_wire_field(data, 'key', 'WorkItemOwner')),
        )


@dataclass
class BridgeAck:
    """Simple acknowledgment."""
    ok: bool


@dataclass
class BridgeBindPayload:
    """Bind a remote runtime to this supervisor."""
    bootstrap_token: BridgeBootstrapToken
    epoch: int
    expected_address: str
    expected_peer_id: str
    member: dict[str, Any]
    protocol_version: BridgeProtocolVersion
    supervisor: BridgePeerSpec


@dataclass
class BridgeBindResponse:
    """Response to a bind command."""
    address: str
    capabilities: BridgeCapabilities
    member_fence: dict[str, Any]
    peer_id: str


@dataclass
class BridgeCapabilities:
    """Capabilities advertised by a member runtime on bind."""
    approval_forwarding: Optional[bool] = None
    autonomous_members: Optional[bool] = None
    current_protocol_version: Optional[BridgeProtocolVersion] = None
    default_protocol_version: Optional[BridgeProtocolVersion] = None
    deliver_member_input: Optional[bool] = None
    destroy_member: Optional[bool] = None
    durable_sessions: Optional[bool] = None
    engine_version: Optional[str] = None
    forked_participants: Optional[bool] = None
    hard_cancel_member: Optional[bool] = None
    interrupt_member: Optional[bool] = None
    mcp: Optional[bool] = None
    member_work_orders: Optional[bool] = None
    memory_store: Optional[bool] = None
    observe_member: Optional[bool] = None
    resolvable_providers: Optional[list[Provider]] = None
    retire_member: Optional[bool] = None
    rotation_observe_hold: Optional[bool] = None
    run_start_hold: Optional[bool] = None
    supported_protocol_versions: Optional[list[BridgeProtocolVersion]] = None
    tracked_input_cancel: Optional[bool] = None
    unwire_member: Optional[bool] = None
    wire_member: Optional[bool] = None


@dataclass
class BridgeDeliveryPayload:
    """Deliver one logical input to a member."""
    content: ContentInput
    epoch: int
    handling_mode: HandlingMode
    input_id: str
    protocol_version: BridgeProtocolVersion
    supervisor: BridgePeerSpec
    bounded_result_spec: Optional[dict[str, Any]] = None
    expected_member: Optional[BridgeMemberIncarnation] = None
    injected_context: Optional[list[ContentInput]] = None
    objective_id: Optional[str] = None
    outcome_tracking: Optional[Literal['interaction']] = None
    system_prompt: Optional[str] = None
    transcript_interaction_id: Optional[str] = None
    transient_turn_context: Optional[str] = None
    turn: Optional[BridgeTurnDirective] = None


@dataclass
class BridgeDeliveryResponse:
    """Full response to a delivery command.

The bridge delivery wire contract advertises only the accept-boundary
outcome (`outcome`) and the canonical input id. There is deliberately no
turn-completion payload here: a `DeliverMemberInput` command acknowledges
admission of one logical input, not the eventual turn result. Turn
completion is observed through the runtime completion seam
(`CompletionFeed` / `CompletionOutcome`), never re-derived onto this
delivery acknowledgement — advertising a completion field that every
producer fills with `None` was pure schema theater and has been removed
so the wire shape matches what is actually delivered."""
    input_id: str
    outcome: BridgeDeliveryOutcome
    canonical_input_id: Optional[str] = None


@dataclass
class BridgeDestroyResponse:
    """Response to a destroy command."""
    inputs_abandoned: int


@dataclass
class BridgeHardCancelPayload:
    """Explicit hard-cancel command payload.

`InterruptMember` is the cooperative boundary-break path. This payload is
intentionally separate so supervisors cannot accidentally collapse boundary
cancellation and immediate user/session interrupt authority onto one wire
command. `operation_id` remains stable across transport retries, while
`expected_run_id` fences the level-triggered request to one exact run: a
delayed retry can observe that run already terminal, but must never cancel a
newer run that subsequently became current."""
    epoch: int
    expected_member: BridgeMemberIncarnation
    expected_run_id: RunId
    operation_id: OperationId
    protocol_version: BridgeProtocolVersion
    reason: str
    supervisor: BridgePeerSpec


@dataclass
class BridgeObservationResponse:
    """Response to an observe command."""
    observed_at: str
    state: BridgeMemberRuntimeState
    accepting_inputs: Optional[bool] = None
    current_run_id: Optional[str] = None
    last_error: Optional[str] = None
    peer_connectivity: Optional[BridgePeerConnectivity] = None


@dataclass
class BridgePeerSpec:
    """Minimal trusted peer identity for supervisor bridge wire messages.

Mirrors `meerkat_core::comms::TrustedPeerDescriptor` (post-C-TRP) but is
self-contained in the contracts crate so neither sender nor receiver
needs a cross-crate dependency for deserialization. Fields stay
stringly at the wire boundary — `peer_id` is the canonical comms routing
UUID, while raw Ed25519 public key material is carried only in `pubkey`.
The typed `PeerId`/`PeerName`/`PeerAddress` atoms are re-hydrated on the
receiving side."""
    address: str
    name: str
    peer_id: str
    pubkey: Optional[list[int]] = None


@dataclass
class BridgePeerWiringPayload:
    """Peer wiring command payload.

`mob_peer_overlay` is present from protocol V3 onward. It is
`#[serde(default, skip_serializing_if)]` so that (a) a V2 wiring payload
emitted by a pre-overlay peer still deserializes here as `None` instead of
erroring on a missing field, and (b) a V3 payload remains byte-identical on
the wire to the pre-Option shape (the field is always `Some` when emitted by
V3 senders). A `None` overlay on a wiring command is rejected by the
receiver with a typed `UnsupportedProtocolVersion` cause."""
    epoch: int
    peer_spec: BridgePeerSpec
    protocol_version: BridgeProtocolVersion
    supervisor: BridgePeerSpec
    mob_peer_overlay: Optional[BridgeMobPeerOverlayHandoff] = None


@dataclass
class BridgeRetireResponse:
    """Response to a retire command."""
    outcome: dict[str, Any]


@dataclass
class BridgeSupervisorPayload:
    """Supervisor authority credentials included in every bridge command."""
    epoch: int
    protocol_version: BridgeProtocolVersion
    supervisor: BridgePeerSpec


@dataclass
class CommsChecksumTokenParams:
    """Typed params for the actionable checksum-token request used by peer
request/response terminal-flow fixtures."""
    subject: str


@dataclass
class CommsChecksumTokenResult:
    """Typed result for a checksum-token peer response."""
    request_intent: CommsChecksumTokenResultIntent
    request_subject: str
    token: str


@dataclass
class CommsPeerLifecycleParams:
    """Typed params for one-way peer lifecycle notifications.

This is the public wire projection of the topology-update payloads that
used to travel as arbitrary JSON. `peer_spec` is the canonical typed
identity when the sender has it; `peer`, `role`, and `description` remain
inert presentation metadata for older projections."""
    peer: str
    description: Optional[str] = None
    peer_spec: Optional[BridgePeerSpec] = None
    role: Optional[str] = None


@dataclass
class CommsPeersParams:
    """Request payload for `comms/peers`."""
    session_id: str


@dataclass
class PeerAddress:
    """Typed peer address: transport atom plus endpoint string.

The `endpoint` is transport-specific (path for `Uds`, `host:port` for
`Tcp`, agent name for `Inproc`) but is carried as a validated `String`
so the transport atom can be branched on without re-parsing."""
    endpoint: str
    transport: PeerTransport


@dataclass
class PeerCapabilitySet:
    """Typed peer capability envelope for peer-directory output.

Extensions are intentionally opaque display/integration metadata. Core
routing, admission, and policy decisions must use typed fields such as
[`PeerDirectoryEntry::sendable_kinds`] instead of consulting this bag."""
    extensions: Optional[dict[str, Any]] = None
    version: Optional[int] = None


@dataclass
class PeerDirectoryEntry:
    """Wire payload for PeerDirectoryEntry."""
    address: PeerAddress
    capabilities: PeerCapabilitySet
    meta: dict[str, Any]
    name: PeerName
    peer_id: PeerId
    sendable_kinds: list[PeerSendability]
    source: PeerDirectorySource


@dataclass
class CommsPeersResult:
    """Response payload for `comms/peers`."""
    peers: list[PeerDirectoryEntry]


@dataclass
class SessionStreamOpenParams:
    """Request payload for `session/stream_open`."""
    session_id: str


@dataclass
class SessionStreamOpenResult:
    """Response payload for `session/stream_open`."""
    opened: bool
    session_id: str
    stream_id: str


@dataclass
class SessionStreamCloseParams:
    """Request payload for `session/stream_close`."""
    stream_id: str


@dataclass
class SessionStreamCloseResult:
    """Response payload for `session/stream_close`."""
    already_closed: bool
    closed: bool
    stream_id: str


@dataclass
class BridgeHostCapabilityRequirements:
    """Capabilities the controller requires the host to preserve before a bind
or rebind may become durable. The clause is computed from existing placed
residency/custody and validated host-side before authority mutation, so an
accepted remote ceremony can never be rejected only afterward by the
controller's machine."""
    autonomous_members: bool
    durable_sessions: bool
    protocol_v4: bool
    tracked_input_cancel: bool


@dataclass
class BridgeMemberIncarnation:
    """Exact cross-host member residency addressed by one directed delivery."""
    agent_identity: str
    binding_generation: int
    fence_token: int
    generation: int
    host_id: str
    member_session_id: str
    mob_id: str


@dataclass
class BridgeTurnCorrelation:
    """Flow-step correlation for a directed turn."""
    run_id: str
    step_id: str


@dataclass
class BridgeTurnDirective:
    """Flow-turn directive attached to a delivery (absent-omitted; fails closed
on pre-V4 receivers via their `deny_unknown_fields` boundary)."""
    correlation: BridgeTurnCorrelation
    tool_overlay: Optional[PublicTurnToolOverlay] = None


@dataclass
class BridgeTurnOutcomeAck:
    """Exact acknowledgement key for one consumed directed-turn terminal.

Agent identity and mob id are implied by the addressed member session;
generation + fence keep a reused input id from pruning a later residency."""
    fence_token: int
    generation: int
    input_id: str


@dataclass
class WireFlowFailureDetail:
    """Presentation detail for a failed directed turn.

`original_utf8_bytes` always names the byte length of the complete source
string. When `truncated` is true, `text` is the largest UTF-8 prefix the
member host could retain while keeping the complete
[`BridgeTurnOutcomeRecord`] within the durable protocol bound."""
    original_utf8_bytes: int
    text: str
    truncated: bool


@dataclass
class BridgeTurnOutcomeRecord:
    """Terminal outcome record for a directed turn, delivered as a sidecar on
`MemberEventsPage` (the event envelope rows themselves stay unchanged —
§7 envelope freeze)."""
    fence_token: int
    generation: int
    input_id: str
    outcome: WireFlowTurnOutcome
    terminal_seq: int
    bounded_result: Optional[Any] = None


@dataclass
class BridgeMobPeerOverlayHandoff:
    """Generated MobMachine peer overlay handoff carried with peer wiring commands."""
    peer_specs: list[BridgePeerSpec]
    recipient_peer_id: str
    topology_epoch: int


# Unique identifier for a run (a single execution of the agent loop).
#
# Core emits this in `RunEvent` and tracks it across the run lifecycle.
RunId = str

# Unique identifier for an operation
OperationId = str

# Cursor into a member's event stream.
#
# `seq` is the owning host's durable `StoredEvent.seq` for the session
# bound at `generation` — NEVER a session-task or per-stream counter. A
# fresh-session respawn starts a new seq domain, while same-session Resume
# continues that session's seqs behind a host-recorded generation floor;
# page replies always carry the current generation so consumers restart at
# the owning host's resolved floor.
class BridgeEventCursorTail(TypedDict, total=False):
    cursor: Required[Literal['tail']]

class BridgeEventCursorAt(TypedDict, total=False):
    cursor: Required[Literal['at']]
    generation: Required[int]
    seq: Required[int]

BridgeEventCursor = BridgeEventCursorTail | BridgeEventCursorAt

# Supervisor bridge nested type BridgeOutboundTaintTarget.
class BridgeOutboundTaintTargetPlaced(TypedDict, total=False):
    placed: Required[BridgeMemberIncarnation]

BridgeOutboundTaintTarget = Literal['peer_only'] | BridgeOutboundTaintTargetPlaced

# Stable terminal class for an exact tracked-input cancellation.
class BridgeTrackedInputCancelOutcomeNoEffect(TypedDict, total=False):
    outcome: Required[Literal['no_effect']]

class BridgeTrackedInputCancelOutcomeCancelled(TypedDict, total=False):
    outcome: Required[Literal['cancelled']]

class BridgeTrackedInputCancelOutcomeTerminal(TypedDict, total=False):
    outcome: Required[Literal['terminal']]
    record: Required[BridgeTurnOutcomeRecord]

BridgeTrackedInputCancelOutcome = BridgeTrackedInputCancelOutcomeNoEffect | BridgeTrackedInputCancelOutcomeCancelled | BridgeTrackedInputCancelOutcomeTerminal

# Transport requested by `live/open`.
#
# Missing means "server default": prefer WebSocket when configured, otherwise
# WebRTC when that is the only configured live transport. This preserves the
# pre-WebRTC `live/open` shape while keeping the new branch typed.
LiveOpenTransport = Literal['websocket', 'webrtc']

# The seven flow-turn terminals plus channel-close (§18.1/§18.11). Closed.
#
# Failure details are structured because the member host may have to retain
# a UTF-8-safe prefix to keep one durable journal row within its protocol
# bound. Consumers can distinguish that representation compaction from the
# original failure itself without parsing prose.
class WireFlowTurnOutcomeExtractionFailedPayload(TypedDict, total=False):
    detail: Required[WireFlowFailureDetail]

class WireFlowTurnOutcomeExtractionFailed(TypedDict, total=False):
    extraction_failed: Required[WireFlowTurnOutcomeExtractionFailedPayload]

class WireFlowTurnOutcomeRunFailedPayload(TypedDict, total=False):
    detail: Required[WireFlowFailureDetail]

class WireFlowTurnOutcomeRunFailed(TypedDict, total=False):
    run_failed: Required[WireFlowTurnOutcomeRunFailedPayload]

class WireFlowTurnOutcomeInteractionFailedPayload(TypedDict, total=False):
    detail: Required[WireFlowFailureDetail]

class WireFlowTurnOutcomeInteractionFailed(TypedDict, total=False):
    interaction_failed: Required[WireFlowTurnOutcomeInteractionFailedPayload]

WireFlowTurnOutcome = Literal['run_completed'] | Literal['extraction_succeeded'] | Literal['interaction_complete'] | Literal['interaction_callback_pending'] | Literal['channel_closed'] | WireFlowTurnOutcomeExtractionFailed | WireFlowTurnOutcomeRunFailed | WireFlowTurnOutcomeInteractionFailed

# Stable discriminant for [`AuthError`]. Used in serialized error summaries
# and for SDK-facing wire codes.
AuthErrorKind = Literal['missing_secret', 'unsupported_combination', 'missing_required_metadata', 'workspace_mismatch', 'stale_credential', 'refresh_required', 'lease_absent', 'user_reauth_required', 'expired', 'refresh_failed', 'resolve_required', 'interactive_login_required', 'host_owned_unavailable', 'io', 'other', 'credential_access_denied', 'credential_interaction_required', 'credential_access_pending', 'credential_store_unavailable', 'source_unavailable']

# Wire projection of `meerkat_core::connection::ConnectionTargetError`'s
# variant set (closed; kinds only — the parameters stay in the diagnostic
# `reason` string).
ConnectionTargetErrorKind = Literal['missing_realm', 'unknown_realm', 'missing_default_binding', 'invalid_realm_id', 'invalid_binding_id', 'realm_config_invalid', 'binding_invalid', 'provider_mismatch', 'realm_chain']

# Closed control-plane scope vocabulary (A9). Grants and bridge scope
# denials speak exactly this set.
WireControlScope = Literal['list', 'read_history', 'subscribe_events', 'send_command', 'cancel', 'retire', 'wire_topology', 'live', 'admin_host', 'admin_grants']

# Typed "host cannot build the member" taxonomy (§14.4). Closed — every
# owning-host build failure maps onto one of these, never a generic
# failure. Externally tagged (like the parent cause enum) so the
# `kind`-named detail fields don't collide with a tag key.
class MemberBuildRejectionUnknownProviderForModelPayload(TypedDict, total=False):
    model: Required[str]

class MemberBuildRejectionUnknownProviderForModel(TypedDict, total=False):
    unknown_provider_for_model: Required[MemberBuildRejectionUnknownProviderForModelPayload]

class MemberBuildRejectionBindingUnresolvablePayload(TypedDict, total=False):
    kind: Required[ConnectionTargetErrorKind]

class MemberBuildRejectionBindingUnresolvable(TypedDict, total=False):
    binding_unresolvable: Required[MemberBuildRejectionBindingUnresolvablePayload]

class MemberBuildRejectionProviderAuthPayload(TypedDict, total=False):
    binding_id: NotRequired[Optional[BindingId]]
    kind: Required[AuthErrorKind]
    provider: NotRequired[Optional[Provider]]
    realm_id: NotRequired[Optional[RealmId]]

class MemberBuildRejectionProviderAuth(TypedDict, total=False):
    provider_auth: Required[MemberBuildRejectionProviderAuthPayload]

class MemberBuildRejectionSelfHostedServerMissingPayload(TypedDict, total=False):
    server_id: Required[str]

class MemberBuildRejectionSelfHostedServerMissing(TypedDict, total=False):
    self_hosted_server_missing: Required[MemberBuildRejectionSelfHostedServerMissingPayload]

MemberBuildRejection = MemberBuildRejectionUnknownProviderForModel | MemberBuildRejectionBindingUnresolvable | MemberBuildRejectionProviderAuth | MemberBuildRejectionSelfHostedServerMissing

# Why a fork that would inherit activation rows was refused.
class ForkInstructionRefusalCausePolicyRefuses(TypedDict, total=False):
    kind: Required[Literal['policy_refuses']]

class ForkInstructionRefusalCauseNotEffectiveInSource(TypedDict, total=False):
    kind: Required[Literal['not_effective_in_source']]

class ForkInstructionRefusalCauseLineageBodyBudgetExceeded(TypedDict, total=False):
    kind: Required[Literal['lineage_body_budget_exceeded']]
    max_bytes: Required[int]

class ForkInstructionRefusalCauseActivation(TypedDict, total=False):
    code: Required[Literal['invalid_request', 'digest_mismatch', 'effective_activation_conflict', 'activation_identity_conflict', 'immutable_revision_conflict', 'recorded_but_not_effective', 'inherited_activation_requires_explicit_activation', 'malformed_activation_history']]
    kind: Required[Literal['activation']]

class ForkInstructionRefusalCauseMemberHostUnsupported(TypedDict, total=False):
    kind: Required[Literal['member_host_unsupported']]

class ForkInstructionRefusalCauseHeadBodyRetired(TypedDict, total=False):
    kind: Required[Literal['head_body_retired']]

ForkInstructionRefusalCause = ForkInstructionRefusalCausePolicyRefuses | ForkInstructionRefusalCauseNotEffectiveInSource | ForkInstructionRefusalCauseLineageBodyBudgetExceeded | ForkInstructionRefusalCauseActivation | ForkInstructionRefusalCauseMemberHostUnsupported | ForkInstructionRefusalCauseHeadBodyRetired

@dataclass
class ForkInstructionRefusal:
    """A durable fork refused before commit because of inherited activation rows.
No child session exists when this is returned."""
    cause: ForkInstructionRefusalCause
    keys: list[list[Any]]
    skills: Optional[list[SkillKey]] = None
    unreadable_skill_loads: Optional[int] = None


# Optional typed domain for tool-configuration change payloads.
ToolConfigChangeDomain = Literal['tool_scope', 'deferred_catalog']

# Operation kind for live tool configuration changes.
ToolConfigChangeOperation = Literal['add', 'remove', 'reload']

# Canonical lifecycle phase for external-tool boundary deltas.
ExternalToolDeltaPhase = Literal['pending', 'applied', 'draining', 'forced', 'failed']

# Bounded operation-local diagnostics. Never expose an environment value,
# credential path, gate token, or secret-bearing command line in this error.
ConfinementRefusal = Literal['invalid_requirement', 'invalid_launch', 'unsupported_requirement', 'backend_unavailable', 'preparation_failed', 'untrusted_configuration_source']

# The typed outcome a resumed session's recorded MCP attachment reports on
# the wire when restore did not simply re-stage it.
McpAttachmentRestoreWireOutcome = Literal['suppressed', 'retired', 'rebound', 'account_changed', 'denied', 'unavailable', 'not_current', 'review_required', 'mismatch', 'stage_failed', 'renewal_required']

# Structured status data for live tool configuration change notifications.
class ToolConfigChangeStatusBoundaryApplied(TypedDict, total=False):
    base_changed: Required[bool]
    kind: Required[Literal['boundary_applied']]
    revision: Required[int]
    visible_changed: Required[bool]

class ToolConfigChangeStatusDeferredCatalogDelta(TypedDict, total=False):
    added_hidden_count: Required[int]
    kind: Required[Literal['deferred_catalog_delta']]
    pending_source_count: Required[int]
    removed_hidden_count: Required[int]

class ToolConfigChangeStatusWarningFailedClosed(TypedDict, total=False):
    error: Required[str]
    kind: Required[Literal['warning_failed_closed']]

class ToolConfigChangeStatusExternalToolDelta(TypedDict, total=False):
    confinement_refusal: NotRequired[Optional[ConfinementRefusal]]
    detail: NotRequired[Optional[str]]
    kind: Required[Literal['external_tool_delta']]
    phase: Required[ExternalToolDeltaPhase]
    restore: NotRequired[Optional[McpAttachmentRestoreWireOutcome]]

ToolConfigChangeStatus = ToolConfigChangeStatusBoundaryApplied | ToolConfigChangeStatusDeferredCatalogDelta | ToolConfigChangeStatusWarningFailedClosed | ToolConfigChangeStatusExternalToolDelta

@dataclass
class SystemNoticePeer:
    """Peer identity carried in a typed comms transcript block.

`id` is the canonical routing identity ([`crate::comms::PeerId`]), serialized
as a hyphenated UUID string on the wire; `display_name` is the presentation
label. Keeping `id` typed lets the projection logic consume the identity
directly instead of re-parsing a `String` back into a `PeerId`."""
    id: PeerId
    display_name: Optional[str] = None


@dataclass
class DeferredCatalogDelta:
    """Additive hidden-catalog delta metadata for runtime notices."""
    added_hidden_names: Optional[list[ToolName]] = None
    pending_sources: Optional[list[str]] = None
    removed_hidden_names: Optional[list[ToolName]] = None


@dataclass
class ToolConfigChangedPayload:
    """Payload for tool configuration change notifications.

The typed `status_info` is the sole owner of the change status; display
text is derived at read time via [`ToolConfigChangedPayload::status_text`].
The lifecycle fact is derived from it too ([`Self::settled`],
[`ToolConfigChangeStatus::is_settled`]). A payload built here is written
with that value as `settled`; a decoded payload keeps the bit it was stored
with ([`ToolConfigLifecycleBit`]), so rows written by 0.9.3 and earlier,
which carry `persisted`, serialize back unchanged."""
    operation: ToolConfigChangeOperation
    status_info: ToolConfigChangeStatus
    target: str
    applied_at_turn: Optional[int] = None
    deferred_catalog_delta: Optional[DeferredCatalogDelta] = None
    domain: Optional[ToolConfigChangeDomain] = None
    persisted: Optional[bool] = None
    settled: Optional[bool] = None


@dataclass
class ScheduleIdParams:
    """Request payload for schedule id lookups."""
    schedule_id: str


@dataclass
class ListSchedulesParams:
    """Request payload for schedule/list."""
    labels: Optional[dict[str, str]] = None
    limit: Optional[int] = None
    offset: Optional[int] = None


@dataclass
class ScheduleOccurrencesParams:
    """Request payload for schedule/occurrences."""
    schedule_id: str
    include_terminal: Optional[bool] = None


@dataclass
class UpdateScheduleParams:
    """Request payload for schedule/update."""
    schedule_id: str
    description: Optional[str] = None
    expected_revision: Optional[int] = None
    labels: Optional[dict[str, str]] = None
    misfire_policy: Optional[dict[str, Any]] = None
    missing_target_policy: Optional[Literal['skip', 'mark_misfired']] = None
    name: Optional[str] = None
    overlap_policy: Optional[Literal['allow_concurrent', 'skip_if_running']] = None
    planning_horizon_days: Optional[int] = None
    planning_horizon_occurrences: Optional[int] = None
    target: Optional[dict[str, Any]] = None
    trigger: Optional[dict[str, Any]] = None
    expires_at_utc: Optional[str] = None
    overdue: Optional[Literal['each', 'latest_only']] = None
    read_at_wake: Optional[list[dict[str, Any]]] = None
    condition: Optional[str] = None
    successor: Optional[str] = None


@dataclass
class WireRenderMetadata:
    """Public render metadata contract for mob member delivery."""
    class_: Literal['user_prompt', 'peer_message', 'peer_request', 'peer_response', 'external_event', 'flow_step', 'continuation', 'system_notice', 'tool_scope_notice', 'ops_progress']
    salience: Optional[Literal['background', 'normal', 'important', 'urgent']] = None


# Typed external peer identity for public mob wiring surfaces.
class WireTrustedPeerIdentityEd25519PublicKey(TypedDict, total=False):
    kind: Required[Literal['ed25519_public_key']]
    public_key: Required[str]

WireTrustedPeerIdentity = WireTrustedPeerIdentityEd25519PublicKey

@dataclass
class WireTrustedPeerSpec:
    """Minimal trusted peer spec for public mob wiring surfaces.

`identity` is required and resolves to the Ed25519 signing public key
plus the canonical comms `PeerId` derived from that key. MCP callers do
not provide raw peer IDs, and missing key material fails at the boundary."""
    address: str
    identity: WireTrustedPeerIdentity
    name: str


@dataclass
class RuntimeStateResult:
    """Response payload for runtime-backed session status projections."""
    state: WireRuntimeState


@dataclass
class RealtimeAudioFormat:
    """Descriptor for an expected or actual realtime audio format."""
    channels: int
    mime_type: str
    sample_rate_hz: int


@dataclass
class RealtimeCapabilities:
    """Provider-session capability projection used by the live adapter to
publish what the negotiated provider session can actually do."""
    interrupt_supported: bool
    tool_lifecycle_events_supported: bool
    transcript_supported: bool
    video_supported: bool
    audio_input_format: Optional[RealtimeAudioFormat] = None
    audio_output_format: Optional[RealtimeAudioFormat] = None
    input_kinds: Optional[list[RealtimeInputKind]] = None
    output_kinds: Optional[list[RealtimeOutputKind]] = None
    turning_modes: Optional[list[RealtimeTurningMode]] = None


@dataclass
class RealtimeTextChunk:
    """A text chunk for realtime ingress/egress."""
    text: str


@dataclass
class RealtimeAudioChunk:
    """An opaque realtime audio chunk with MIME + format metadata.

Both sender and receiver MUST stamp `sample_rate_hz` and `channels` so the
transport layer can validate against the provider session's negotiated
format instead of silently producing garbled audio when an ESP32 or browser
client ships the wrong rate."""
    channels: int
    data: str
    mime_type: str
    sample_rate_hz: int


@dataclass
class RealtimeVideoChunk:
    """An opaque realtime video chunk with MIME metadata."""
    data: str
    mime_type: str


@dataclass
class RealtimeImageChunk:
    """An opaque still-image chunk for vision-capable realtime models.

`mime_type` is the IANA type of the encoded bytes; supported formats are
provider-specific. The current OpenAI Realtime adapter accepts only
`image/png` and `image/jpeg`. `data` is the base64-encoded image; the
provider seam renders it into the provider-native form (for OpenAI
Realtime, an `input_image` content part carrying a data URL)."""
    data: str
    idempotency_key: str
    mime_type: str


@dataclass
class LiveOpenParams:
    """Request payload for `live/open`.

R3-1 (P1): `turning_mode` lets callers pick between the provider-managed
(server-VAD) flow and the explicit-commit flow. The G9 typed text-only
`live/commit_input { response_modality: text }` path requires
`ExplicitCommit` because the OpenAI realtime API rejects
`input_audio_buffer.commit` unless the session was opened with explicit
commit semantics (server VAD owns commits otherwise). Pre-R3-1 the
handler hard-coded `ProviderManaged`, which made the typed text-only
path unreachable on a public channel — calling it killed the channel
instead of producing sideband text.

Default (`None`) preserves the prior wire shape: callers that omit the
field get `ProviderManaged`, matching the legacy behavior."""
    session_id: str
    execution_identity: Optional[dict[str, Any]] = None
    seed_max_chars: Optional[int] = None
    transport: Optional[LiveOpenTransport] = None
    turning_mode: Optional[RealtimeTurningMode] = None


@dataclass
class WireLiveChannelCapabilities:
    """Wire projection of [`meerkat_core::live_adapter::LiveChannelCapabilities`].

Typed-boolean matrix advertised when a live channel opens. SDK consumers
(Python `client.py`, TypeScript `client.ts`, Web SDK) get typed access to
`image_in` / `video_in` / `transcript_supported` etc. without needing to
hand-decode an opaque JSON object. CC5: closes the typed-surface gap that
hid T8's "anticipate `gpt-realtime-2`" goal at the SDK boundary.

Field shape mirrors the core type 1:1 — adding a new capability requires
extending both the core type and this mirror; the `From` impls below
fail-closed if a field is dropped (compile error: missing field). New
modalities appear here as additional typed booleans, never as
stringly-typed lists or provider-specific enums."""
    audio_in: bool
    audio_out: bool
    barge_in_supported: bool
    image_in: bool
    provider_native_resume: bool
    text_in: bool
    text_out: bool
    transcript_supported: bool
    video_in: bool


# Wire projection of [`meerkat_core::live_adapter::LiveContinuityMode`].
#
# Internally-tagged on `mode` (snake_case) — matches the core enum's serde
# shape exactly so the wire payload is byte-identical. CC6: closes the
# typed-surface gap. SDK consumers get a discriminated union (TS) or
# tagged-variant (Python) instead of a raw JSON blob, and the
# `ProviderNativeResume { provider_session_id }` payload field is visible
# to schema codegen.
#
# **Breaking-change note (pre-1.0 dogma, no shims):** T12 already moved the
# core enum from a bare-string serde shape (`"transcript_only"`) to the
# internally-tagged form (`{"mode":"transcript_only"}`). This wire mirror
# makes that shape change visible to schema codegen and SDK clients.
class WireLiveContinuityModeFresh(TypedDict, total=False):
    mode: Required[Literal['fresh']]

class WireLiveContinuityModeTranscriptOnly(TypedDict, total=False):
    mode: Required[Literal['transcript_only']]

class WireLiveContinuityModeDegraded(TypedDict, total=False):
    mode: Required[Literal['degraded']]

class WireLiveContinuityModeProviderNativeResume(TypedDict, total=False):
    mode: Required[Literal['provider_native_resume']]
    provider_session_id: Required[str]

class WireLiveContinuityModeUnknown(TypedDict, total=False):
    debug: Required[str]
    mode: Required[Literal['unknown']]

WireLiveContinuityMode = WireLiveContinuityModeFresh | WireLiveContinuityModeTranscriptOnly | WireLiveContinuityModeDegraded | WireLiveContinuityModeProviderNativeResume | WireLiveContinuityModeUnknown

# Wire projection of [`meerkat_core::live_adapter::LiveTransportBootstrap`].
#
# Internally-tagged on `transport` (snake_case) — matches the core enum's
# serde shape exactly so the wire payload is byte-identical. G8 (P2):
# closes the typed-surface gap that left `transport: unknown` in TS and
# `Any` in Python at the SDK boundary.
#
# The core enum is `#[non_exhaustive]`; new transports (e.g. WebRTC
# reintroduction per Round-4 T4) appear here as additional typed variants
# rather than as a free-form JSON blob.
class WireLiveTransportBootstrapWebsocket(TypedDict, total=False):
    token: Required[str]
    transport: Required[Literal['websocket']]
    url: Required[str]

class WireLiveTransportBootstrapWebrtc(TypedDict, total=False):
    answer_method: Required[str]
    http_url: NotRequired[Optional[str]]
    token: Required[str]
    transport: Required[Literal['webrtc']]

class WireLiveTransportBootstrapUnknown(TypedDict, total=False):
    debug: Required[str]
    transport: Required[Literal['unknown']]

WireLiveTransportBootstrap = WireLiveTransportBootstrapWebsocket | WireLiveTransportBootstrapWebrtc | WireLiveTransportBootstrapUnknown

# An advisory on a successful live/open: something the open went ahead
# without. The vocabulary may grow: a reader keeps an advisory it does not
# know as it was sent.
WireLiveOpenAdvisory = Literal['staged_prompt_refused'] | str

@dataclass
class LiveOpenResult:
    """Response payload for `live/open`.

`capabilities`, `continuity`, and `transport` are typed wire-side mirrors
of the core `LiveChannelCapabilities` / `LiveContinuityMode` /
`LiveTransportBootstrap` so SDK codegen sees the real shape (typed
booleans, internally-tagged variant payloads, discriminated transport
union) instead of an opaque JSON blob. CC5/CC6 (PR #650 verifier
follow-up); G8 (P2): `transport` typed-mirror.

`Eq`: all fields are strings/enums/bools, and the bridge reply chain
(`BridgeReply::MemberLiveChannelOpened`) requires it."""
    capabilities: WireLiveChannelCapabilities
    channel_id: str
    continuity: WireLiveContinuityMode
    transport: WireLiveTransportBootstrap
    advisories: Optional[list[WireLiveOpenAdvisory]] = None


@dataclass
class LiveWebrtcAnswerParams:
    """Request payload for `live/webrtc/answer`."""
    channel_id: str
    offer_sdp: str
    token: str


@dataclass
class LiveWebrtcAnswerResult:
    """Response payload for `live/webrtc/answer`."""
    answer_sdp: str


@dataclass
class LiveChannelParams:
    """Request payload for `live/status`, `live/close`, and `live/interrupt`.
They all take the same `{channel_id}` shape; this struct is the typed
name for it.

`live/commit_input` no longer uses this shape — it carries an optional
`response_modality` override (G9) so callers can request a text-only
response on an audio-first channel without flipping the channel
modality. See [`LiveCommitInputParams`]."""
    channel_id: str


@dataclass
class WireLiveProviderInputLatencyReading:
    """One provider input latency reading: how far the provider's input
processing ran behind the audio it had received, measured when its
reflected input clock read `measured_at_reflected_clock_ms`."""
    backlog_ms: int
    measured_at_reflected_clock_ms: int


@dataclass
class WireLiveProviderInputLatency:
    """Provider input latency telemetry for a live channel: the latest reading
beside the provider's current reflected input clock. A reading whose
`measured_at_reflected_clock_ms` trails `reflected_input_clock_ms` by a
long way is stale (no input transcript has arrived since), visible from
the provider's own clock. A measurement, never a status."""
    reflected_input_clock_ms: int
    latest: Optional[WireLiveProviderInputLatencyReading] = None


@dataclass
class LiveStatusResult:
    """Response payload for `live/status`.

R6-3 (P2): `status` is now the typed [`WireLiveAdapterStatus`] mirror
(with R5-3's `Unknown { debug }` floor) instead of the core
[`LiveAdapterStatus`] under a `schemars(with = "serde_json::Value")`
shroud. SDK codegen emits the typed discriminated union (TS) / typed
dict union (Python) for `live/status` instead of `unknown` / `Any`.
The runtime handler converts core → wire at the boundary; clients
that fully understood the previous JSON shape see byte-identical
payloads (the wire mirror serializes byte-compatible with the core
enum — see `wire_live_adapter_status_byte_compatible_with_core`)."""
    channel_id: str
    status: WireLiveAdapterStatus
    provider_input_latency: Optional[WireLiveProviderInputLatency] = None


@dataclass
class LiveAssistantOutputAvailableParams:
    """Ephemeral control notification emitted after the server has admitted one
exact assistant playback target.

The opaque `output_id` is the only client control handle. Provider turn,
response, item, delta, and interaction identities remain server-internal.
A surface publishes this payload only after the canonical live host has
applied the corresponding provider observation."""
    channel_id: str
    content_index: int
    output_id: str


@dataclass
class LiveMediaHealthRequestedParams:
    """Runtime request notification `live/media_health_requested`: at the typed
end of a channel's first assistant output (its first segment settled with
a non-empty transcript), the runtime asks the client for its raw
decoded-audio counters from the channel's media start to now (nothing was
audible before the first output). The `output_id` is only the report key;
that output is already settled and is not a playback handle. The client
answers with `live/media_health`. A client that never answers leaves the
output unjudged."""
    channel_id: str
    output_id: str


# The playback a `live/assistant_playback_hint` asks the client for.
LiveAssistantPlaybackHint = Literal['duck', 'restore']

@dataclass
class LiveAssistantPlaybackHintParams:
    """Runtime notification `live/assistant_playback_hint`: a barge-in playback
hint for the channel's assistant audio. The user hears the assistant until
the provider stops sending audio and the client drains what is already in
flight; a client that applies `duck` silences it as soon as the user's
speech and assistant audio overlap instead, and `restore` ends the duck. The runtime derives both from
the provider's reflected input and output audio on the provider's audio
clock; a client that ignores them plays as before."""
    channel_id: str
    hint: LiveAssistantPlaybackHint


@dataclass
class LiveMediaHealthParams:
    """`live/media_health` request: the client's raw decoded-audio counters from
the channel's media start to now, for the output a
`live/media_health_requested` notification named. The runtime judges them;
the client never sends a verdict."""
    audible_frames: int
    channel_id: str
    decoded_frames: int
    max_rms: float
    output_id: str


# The runtime's verdict on one `live/media_health` report.
LiveMediaHealthVerdict = Literal['audible', 'media_fault']

@dataclass
class LiveMediaHealthResult:
    """`live/media_health` result."""
    verdict: LiveMediaHealthVerdict
    reopen_recommended: Optional[bool] = None


@dataclass
class LiveSendInputParams:
    """Request payload for `live/send_input`.

**`BREAKING_LIVE_WIRE_FORMAT_V1`** (H48): `chunk` is a nested object, not
a flattened sibling of `channel_id`. WS protocol clients that piggyback on
this shape must use the nested form."""
    channel_id: str
    chunk: LiveInputChunkWire


@dataclass
class LiveSendInputErrorData:
    """Typed JSON-RPC error data for scoped `live/send_input` rejections.

The channel remains usable; callers route on the structured adapter error
code instead of parsing the human-readable JSON-RPC error message."""
    error_code: WireLiveAdapterErrorCode


@dataclass
class LiveTruncateParams:
    """Request payload for `live/truncate`.

`item_id` and `content_index` are the provider-side handle for the
assistant item being truncated; `audio_played_ms` is the client-tracked
playback cursor at the moment of truncation. There is no server-side
playback-cursor read API — clients track playback locally and pass the
cursor in here when they want to truncate."""
    audio_played_ms: int
    channel_id: str
    content_index: Optional[int] = None
    item_id: Optional[str] = None
    output_id: Optional[str] = None
    reported_playback_prefix: Optional[str] = None


@dataclass
class LivePlaybackCompleteParams:
    """Request payload for live/playback_complete."""
    channel_id: str
    output_id: str


# Wire projection of [`meerkat_core::live_adapter::LiveResponseModality`].
#
# Internally-tagged on `modality` (snake_case) — matches the core enum's
# serde shape exactly so the wire payload is byte-identical. G9: closes
# the typed-surface gap so SDK clients can pick `audio` vs `text` on a
# per-response basis without round-tripping through a free-form string.
#
# The core enum is `#[non_exhaustive]`; new modalities (e.g. structured
# output, image) appear here as additional typed variants.
#
# R5-3 (P3): no longer `Copy` because `Unknown { debug: String }` carries
# an owned payload. The enum is small and conversions across the boundary
# move-or-clone, so the loss of `Copy` is not material at call sites.
class WireLiveResponseModalityAudio(TypedDict, total=False):
    modality: Required[Literal['audio']]

class WireLiveResponseModalityText(TypedDict, total=False):
    modality: Required[Literal['text']]

class WireLiveResponseModalityUnknown(TypedDict, total=False):
    debug: Required[str]
    modality: Required[Literal['unknown']]

WireLiveResponseModality = WireLiveResponseModalityAudio | WireLiveResponseModalityText | WireLiveResponseModalityUnknown

@dataclass
class LiveCommitInputParams:
    """Request payload for `live/commit_input`.

G9: optional `response_modality` lets the caller request a text-only
response on an otherwise-audio channel without flipping the channel
modality. `None` keeps the channel default (`audio` for the OpenAI
realtime adapter today)."""
    channel_id: str
    response_modality: Optional[WireLiveResponseModality] = None


# Status of a `live/refresh` request relative to the adapter pump.
#
# R4-5 (P3): the refresh path is asynchronous — host queue acceptance happens
# before the adapter pump has applied the resulting `session.update`. The
# realtime stream is the source of truth for the actual refresh outcome
# (failures surface as `LiveAdapterObservation::Error`).
#
# Today generated runtime authority emits only `Queued`. The enum is
# `#[non_exhaustive]` so a future generated contract can add a typed status
# without changing the object shape. SDK consumers must route on the string
# value and fail closed for values outside the generated contract they were
# built with.
#
# Serializes as a plain string (no envelope) so [`LiveRefreshResult`] keeps
# SDK codegen on the simple-struct path.
LiveRefreshStatus = Literal['queued']

@dataclass
class LiveRefreshResult:
    """Response payload for `live/refresh`.

R4-5 (P3): replaces the previous untyped `{"refresh_enqueued": true}`
JSON blob with the typed `status` discriminator. Clients route on
`status`.

See [`LiveRefreshStatus`] for the variant set and the contract on
asynchronous adapter-pump application."""
    status: LiveRefreshStatus


# Typed public result class for `live/close`.
#
# Today generated runtime authority emits only `Closed`. The enum is
# `#[non_exhaustive]` so future generated contracts can add explicit result
# classes without changing the object shape.
LiveCloseStatus = Literal['closed']

@dataclass
class LiveCloseResult:
    """Response payload for `live/close`.

Clients route on the typed `status` discriminator."""
    status: LiveCloseStatus


# Typed public result class for `live/send_input`.
#
# Today generated runtime authority emits only `Sent`. The enum is
# `#[non_exhaustive]` so future generated contracts can add explicit result
# classes without changing the object shape.
LiveSendInputStatus = Literal['sent']

@dataclass
class LiveSendInputResult:
    """Response payload for `live/send_input`.

Clients route on the typed `status` discriminator."""
    status: LiveSendInputStatus


# Typed public result class for `live/commit_input`.
#
# Today generated runtime authority emits only `Committed`. The enum is
# `#[non_exhaustive]` so future generated contracts can add explicit result
# classes without changing the object shape.
LiveCommitInputStatus = Literal['committed']

@dataclass
class LiveCommitInputResult:
    """Response payload for `live/commit_input`.

Clients route on the typed `status` discriminator."""
    status: LiveCommitInputStatus


# Typed public result class for `live/interrupt`.
#
# Today generated runtime authority emits only `Interrupted`. The enum is
# `#[non_exhaustive]` so future generated contracts can add explicit result
# classes without changing the object shape.
LiveInterruptStatus = Literal['interrupted']

@dataclass
class LiveInterruptResult:
    """Response payload for `live/interrupt`.

Clients route on the typed `status` discriminator."""
    status: LiveInterruptStatus


# Typed public result class for `live/truncate`.
#
# Today generated runtime authority emits only `Truncated`. The enum is
# `#[non_exhaustive]` so future generated contracts can add explicit result
# classes without changing the object shape.
LiveTruncateStatus = Literal['truncated']

@dataclass
class LiveTruncateResult:
    """Response payload for `live/truncate`.

Clients route on the typed `status` discriminator."""
    status: LiveTruncateStatus


# Wire projection of LivePlaybackCompleteStatus (today: only `completed`).
LivePlaybackCompleteStatus = Literal['completed']

@dataclass
class LivePlaybackCompleteResult:
    """Response payload for live/playback_complete: typed `status` discriminator."""
    status: LivePlaybackCompleteStatus


# Public-wire mirror of [`RealtimeTranscriptEvent`].
#
# The core event stream also contains
# [`RealtimeTranscriptEvent::UserContentFinal`], an internal canonical-state
# command that may carry inline image bytes. That variant is deliberately
# absent here, making private user content unrepresentable on
# [`WireLiveAdapterObservation`] by construction rather than relying on each
# transport to remember an output filter.
#
# The schema retains the historical `RealtimeTranscriptEvent` name so SDK
# consumers keep the existing generated type name while the Rust public wire
# surface gains a distinct, safe type.
class RealtimeTranscriptEventItemObserved(TypedDict, total=False):
    item_id: Required[str]
    previous_item_id: NotRequired[Optional[str]]
    response_id: NotRequired[Optional[str]]
    role: Required[RealtimeTranscriptRole]
    type: Required[Literal['item_observed']]

class RealtimeTranscriptEventItemSkipped(TypedDict, total=False):
    item_id: Required[str]
    previous_item_id: NotRequired[Optional[str]]
    type: Required[Literal['item_skipped']]

class RealtimeTranscriptEventUserTranscriptFinal(TypedDict, total=False):
    content_index: Required[int]
    item_id: Required[str]
    previous_item_id: NotRequired[Optional[str]]
    text: Required[str]
    type: Required[Literal['user_transcript_final']]

class RealtimeTranscriptEventAssistantTextDelta(TypedDict, total=False):
    content_index: Required[int]
    delta: Required[str]
    delta_id: Required[str]
    item_id: Required[str]
    previous_item_id: NotRequired[Optional[str]]
    response_id: Required[str]
    type: Required[Literal['assistant_text_delta']]

class RealtimeTranscriptEventAssistantTranscriptDelta(TypedDict, total=False):
    content_index: Required[int]
    delta: Required[str]
    delta_id: Required[str]
    item_id: Required[str]
    previous_item_id: NotRequired[Optional[str]]
    response_id: Required[str]
    type: Required[Literal['assistant_transcript_delta']]

class RealtimeTranscriptEventAssistantTranscriptTruncated(TypedDict, total=False):
    content_index: Required[int]
    item_id: Required[str]
    response_id: Required[str]
    text: Required[str]
    type: Required[Literal['assistant_transcript_truncated']]

class RealtimeTranscriptEventAssistantTranscriptFinalText(TypedDict, total=False):
    content_index: Required[int]
    item_id: Required[str]
    response_id: Required[str]
    text: Required[str]
    type: Required[Literal['assistant_transcript_final_text']]

class RealtimeTranscriptEventAssistantTurnCompleted(TypedDict, total=False):
    response_id: Required[str]
    stop_reason: Required[Literal['end_turn', 'tool_use', 'max_tokens', 'stop_sequence', 'content_filter', 'cancelled', 'refusal', 'pause_turn', 'context_window_exceeded']]
    type: Required[Literal['assistant_turn_completed']]
    usage: Required[dict[str, Any]]

class RealtimeTranscriptEventAssistantTurnInterrupted(TypedDict, total=False):
    response_id: Required[str]
    type: Required[Literal['assistant_turn_interrupted']]

class RealtimeTranscriptEventAssistantTurnFailed(TypedDict, total=False):
    response_id: Required[str]
    type: Required[Literal['assistant_turn_failed']]

RealtimeTranscriptEvent = RealtimeTranscriptEventItemObserved | RealtimeTranscriptEventItemSkipped | RealtimeTranscriptEventUserTranscriptFinal | RealtimeTranscriptEventAssistantTextDelta | RealtimeTranscriptEventAssistantTranscriptDelta | RealtimeTranscriptEventAssistantTranscriptTruncated | RealtimeTranscriptEventAssistantTranscriptFinalText | RealtimeTranscriptEventAssistantTurnCompleted | RealtimeTranscriptEventAssistantTurnInterrupted | RealtimeTranscriptEventAssistantTurnFailed

# Provider-neutral role for a realtime transcript item.
RealtimeTranscriptRole = Literal['user', 'assistant']

# Wire mirror of [`meerkat_core::live_adapter::LiveDegradationReason`].
#
# Internally-tagged on `kind` (snake_case) — matches the core enum's serde
# shape exactly. SDK consumers route on `kind` to distinguish the
# non-payload variants from the typed `other { detail }` payload.
class WireLiveDegradationReasonRateLimited(TypedDict, total=False):
    kind: Required[Literal['rate_limited']]

class WireLiveDegradationReasonProviderThrottled(TypedDict, total=False):
    kind: Required[Literal['provider_throttled']]

class WireLiveDegradationReasonNetworkUnstable(TypedDict, total=False):
    kind: Required[Literal['network_unstable']]

class WireLiveDegradationReasonOther(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['other']]

class WireLiveDegradationReasonUnknown(TypedDict, total=False):
    debug: Required[str]
    kind: Required[Literal['unknown']]

WireLiveDegradationReason = WireLiveDegradationReasonRateLimited | WireLiveDegradationReasonProviderThrottled | WireLiveDegradationReasonNetworkUnstable | WireLiveDegradationReasonOther | WireLiveDegradationReasonUnknown

# Typed cause of a runtime-initiated live channel close.
WireLiveCloseReason = Literal['media_fault']

# Wire mirror of [`meerkat_core::live_adapter::LiveAdapterStatus`].
#
# Internally-tagged on `status` (snake_case). The `degraded` variant
# references [`WireLiveDegradationReason`] so the typed reason is visible at
# the SDK boundary.
class WireLiveAdapterStatusIdle(TypedDict, total=False):
    status: Required[Literal['idle']]

class WireLiveAdapterStatusOpening(TypedDict, total=False):
    status: Required[Literal['opening']]

class WireLiveAdapterStatusReady(TypedDict, total=False):
    status: Required[Literal['ready']]

class WireLiveAdapterStatusDegraded(TypedDict, total=False):
    reason: Required[WireLiveDegradationReason]
    status: Required[Literal['degraded']]

class WireLiveAdapterStatusClosing(TypedDict, total=False):
    status: Required[Literal['closing']]

class WireLiveAdapterStatusClosed(TypedDict, total=False):
    reason: NotRequired[Optional[WireLiveCloseReason]]
    reopen_recommended: NotRequired[bool]
    status: Required[Literal['closed']]

class WireLiveAdapterStatusUnknown(TypedDict, total=False):
    debug: Required[str]
    status: Required[Literal['unknown']]

WireLiveAdapterStatus = WireLiveAdapterStatusIdle | WireLiveAdapterStatusOpening | WireLiveAdapterStatusReady | WireLiveAdapterStatusDegraded | WireLiveAdapterStatusClosing | WireLiveAdapterStatusClosed | WireLiveAdapterStatusUnknown

# Wire projection of LiveConfigRejectionReason (tagged on `kind`).
class WireLiveConfigRejectionReasonChannelIdentitySwap(TypedDict, total=False):
    auth_binding_changed: NotRequired[bool]
    from_model: Required[str]
    from_provider: Required[WireProvider]
    kind: Required[Literal['channel_identity_swap']]
    to_model: Required[str]
    to_provider: Required[WireProvider]

class WireLiveConfigRejectionReasonNonRealtimeResolution(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['non_realtime_resolution']]

class WireLiveConfigRejectionReasonImageInputNotImplemented(TypedDict, total=False):
    kind: Required[Literal['image_input_not_implemented']]

class WireLiveConfigRejectionReasonImageInputUnsupportedMime(TypedDict, total=False):
    kind: Required[Literal['image_input_unsupported_mime']]
    mime_type: Required[str]

class WireLiveConfigRejectionReasonImageInputContentMismatch(TypedDict, total=False):
    kind: Required[Literal['image_input_content_mismatch']]
    mime_type: Required[str]

class WireLiveConfigRejectionReasonImageInputInvalidBase64(TypedDict, total=False):
    kind: Required[Literal['image_input_invalid_base64']]

class WireLiveConfigRejectionReasonImageInputTooLarge(TypedDict, total=False):
    actual_bytes: Required[int]
    kind: Required[Literal['image_input_too_large']]
    max_bytes: Required[int]

class WireLiveConfigRejectionReasonImageInputIdempotencyKeyInvalid(TypedDict, total=False):
    actual_bytes: Required[int]
    kind: Required[Literal['image_input_idempotency_key_invalid']]
    max_bytes: Required[int]

class WireLiveConfigRejectionReasonImageInputIdempotencyConflict(TypedDict, total=False):
    kind: Required[Literal['image_input_idempotency_conflict']]

class WireLiveConfigRejectionReasonImageInputHistoryBudgetExceeded(TypedDict, total=False):
    kind: Required[Literal['image_input_history_budget_exceeded']]
    max_decoded_bytes: Required[int]

class WireLiveConfigRejectionReasonImageInputRequiresCommit(TypedDict, total=False):
    kind: Required[Literal['image_input_requires_commit']]

class WireLiveConfigRejectionReasonInputTooLarge(TypedDict, total=False):
    actual_bytes: Required[int]
    kind: Required[Literal['input_too_large']]
    max_bytes: Required[int]

class WireLiveConfigRejectionReasonInputBackpressured(TypedDict, total=False):
    kind: Required[Literal['input_backpressured']]
    max_pending_bytes: Required[int]

class WireLiveConfigRejectionReasonImageInputBackpressured(TypedDict, total=False):
    kind: Required[Literal['image_input_backpressured']]
    max_pending_bytes: Required[int]

class WireLiveConfigRejectionReasonImageInputTransportUnsupported(TypedDict, total=False):
    kind: Required[Literal['image_input_transport_unsupported']]
    transport: Required[str]

class WireLiveConfigRejectionReasonVideoFrameInputNotImplemented(TypedDict, total=False):
    kind: Required[Literal['video_frame_input_not_implemented']]

class WireLiveConfigRejectionReasonUnsupportedInputChunkVariant(TypedDict, total=False):
    kind: Required[Literal['unsupported_input_chunk_variant']]

class WireLiveConfigRejectionReasonRefreshModelSwap(TypedDict, total=False):
    from_model: Required[str]
    kind: Required[Literal['refresh_model_swap']]
    to_model: Required[str]

class WireLiveConfigRejectionReasonRefreshProviderSwap(TypedDict, total=False):
    from_provider: Required[WireProvider]
    kind: Required[Literal['refresh_provider_swap']]
    to_provider: Required[WireProvider]

class WireLiveConfigRejectionReasonRefreshAudioConfigMismatch(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['refresh_audio_config_mismatch']]

class WireLiveConfigRejectionReasonRefreshTranscriptRewriteRequiresReopen(TypedDict, total=False):
    kind: Required[Literal['refresh_transcript_rewrite_requires_reopen']]

class WireLiveConfigRejectionReasonAudioInputFormatMismatch(TypedDict, total=False):
    actual_channels: Required[int]
    actual_sample_rate_hz: Required[int]
    expected_channels: Required[int]
    expected_sample_rate_hz: Required[int]
    kind: Required[Literal['audio_input_format_mismatch']]

class WireLiveConfigRejectionReasonOther(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['other']]

class WireLiveConfigRejectionReasonUnknown(TypedDict, total=False):
    debug: Required[str]
    kind: Required[Literal['unknown']]

WireLiveConfigRejectionReason = WireLiveConfigRejectionReasonChannelIdentitySwap | WireLiveConfigRejectionReasonNonRealtimeResolution | WireLiveConfigRejectionReasonImageInputNotImplemented | WireLiveConfigRejectionReasonImageInputUnsupportedMime | WireLiveConfigRejectionReasonImageInputContentMismatch | WireLiveConfigRejectionReasonImageInputInvalidBase64 | WireLiveConfigRejectionReasonImageInputTooLarge | WireLiveConfigRejectionReasonImageInputIdempotencyKeyInvalid | WireLiveConfigRejectionReasonImageInputIdempotencyConflict | WireLiveConfigRejectionReasonImageInputHistoryBudgetExceeded | WireLiveConfigRejectionReasonImageInputRequiresCommit | WireLiveConfigRejectionReasonInputTooLarge | WireLiveConfigRejectionReasonInputBackpressured | WireLiveConfigRejectionReasonImageInputBackpressured | WireLiveConfigRejectionReasonImageInputTransportUnsupported | WireLiveConfigRejectionReasonVideoFrameInputNotImplemented | WireLiveConfigRejectionReasonUnsupportedInputChunkVariant | WireLiveConfigRejectionReasonRefreshModelSwap | WireLiveConfigRejectionReasonRefreshProviderSwap | WireLiveConfigRejectionReasonRefreshAudioConfigMismatch | WireLiveConfigRejectionReasonRefreshTranscriptRewriteRequiresReopen | WireLiveConfigRejectionReasonAudioInputFormatMismatch | WireLiveConfigRejectionReasonOther | WireLiveConfigRejectionReasonUnknown

# Wire mirror of [`meerkat_core::live_adapter::LiveAdapterErrorCode`].
#
# Internally-tagged on `code` (snake_case). SDK consumers route on `code`
# to distinguish payload-less variants from typed payload variants
# (`config_rejected { reason }`, `other { raw }`). FIX-SDK-OBS: makes the
# R5-9 `CommandRejected` observation's typed code visible at the SDK
# boundary instead of a free-form blob.
#
# R5-2 (P2 dogma): `config_rejected.reason` is now a typed
# [`WireLiveConfigRejectionReason`] mirror so SDK consumers route on the
# variant rather than parsing English from the previous free-form
# `String`.
class WireLiveAdapterErrorCodeConnectionFailed(TypedDict, total=False):
    code: Required[Literal['connection_failed']]

class WireLiveAdapterErrorCodeConnectionLost(TypedDict, total=False):
    code: Required[Literal['connection_lost']]

class WireLiveAdapterErrorCodeConfigRejected(TypedDict, total=False):
    code: Required[Literal['config_rejected']]
    reason: Required[WireLiveConfigRejectionReason]

class WireLiveAdapterErrorCodeProviderError(TypedDict, total=False):
    code: Required[Literal['provider_error']]

class WireLiveAdapterErrorCodeAuthenticationFailed(TypedDict, total=False):
    code: Required[Literal['authentication_failed']]

class WireLiveAdapterErrorCodeInternalError(TypedDict, total=False):
    code: Required[Literal['internal_error']]

class WireLiveAdapterErrorCodeOther(TypedDict, total=False):
    code: Required[Literal['other']]
    raw: Required[str]

class WireLiveAdapterErrorCodeUnknown(TypedDict, total=False):
    code: Required[Literal['unknown']]
    debug: Required[str]

WireLiveAdapterErrorCode = WireLiveAdapterErrorCodeConnectionFailed | WireLiveAdapterErrorCodeConnectionLost | WireLiveAdapterErrorCodeConfigRejected | WireLiveAdapterErrorCodeProviderError | WireLiveAdapterErrorCodeAuthenticationFailed | WireLiveAdapterErrorCodeInternalError | WireLiveAdapterErrorCodeOther | WireLiveAdapterErrorCodeUnknown

# Wire mirror of [`LiveResponseFailureStatus`].
#
# The known statuses serialize as plain strings (`"failed"`,
# `"incomplete"`, `"in_progress"`), so clients route on `failure.status`.
class WireLiveResponseFailureStatusUnknownPayload(TypedDict, total=False):
    debug: Required[str]

class WireLiveResponseFailureStatusUnknown(TypedDict, total=False):
    unknown: Required[WireLiveResponseFailureStatusUnknownPayload]

WireLiveResponseFailureStatus = Literal['failed'] | Literal['incomplete'] | Literal['in_progress'] | WireLiveResponseFailureStatusUnknown

# Wire mirror of [`LiveResponseFailure`]: how a live response ended without
# completing. Route on `status`; `reason`, `code` and `message` repeat what
# the provider said and are diagnostics only.
class WireLiveResponseFailure(TypedDict, total=False):
    code: NotRequired[Optional[str]]
    message: NotRequired[Optional[str]]
    reason: NotRequired[Optional[str]]
    status: Required[WireLiveResponseFailureStatus]


# Wire mirror of [`meerkat_core::live_adapter::LiveAdapterObservation`].
#
# FIX-SDK-OBS: closes the R5-4 verifier gap. The core enum is the canonical
# shape adapters emit, but it is not registered for schema emission and is
# therefore invisible at the SDK boundary - browser/Python clients receive
# observations as untyped JSON and cannot type-narrow on
# `assistant_audio_chunk` (to read the new `item_id` / `response_id` /
# `content_index` fields driving `live/truncate`) or on `command_rejected`
# (a typed channel-survives error introduced in R5-9). The wire mirror
# makes every variant visible to schema codegen and produces a discriminated
# TypeScript union / typed Python `TypedDict` union.
#
# Serde shape mirrors the public subset of the core enum: internally-tagged
# on `observation` (snake_case). Round-trip with public core variants is
# byte-identical (see `wire_live_adapter_observation_byte_compatible_with_core`).
#
# Field types reference other wire mirrors where they exist
# ([`WireStopReason`], [`crate::wire::WireUsage`], [`WireLiveAdapterStatus`],
# [`WireLiveAdapterErrorCode`]) and the public-safe
# [`WireRealtimeTranscriptEvent`].
#
# Audio data is base64-encoded on the wire (matches the core
# [`LiveAdapterObservation::AssistantAudioChunk`] base64 mode); the wire
# mirror carries `data` as a `String` so the schema emits `String` instead
# of an opaque `Vec<u8>` JSON-array shape.
class WireLiveAdapterObservationReady(TypedDict, total=False):
    observation: Required[Literal['ready']]

class WireLiveAdapterObservationUserTranscriptFinal(TypedDict, total=False):
    content_index: NotRequired[Optional[int]]
    observation: Required[Literal['user_transcript_final']]
    previous_item_id: NotRequired[Optional[str]]
    provider_item_id: NotRequired[Optional[str]]
    text: Required[str]

class WireLiveAdapterObservationAssistantTextDelta(TypedDict, total=False):
    content_index: NotRequired[Optional[int]]
    delta: Required[str]
    delta_id: NotRequired[Optional[str]]
    observation: Required[Literal['assistant_text_delta']]
    previous_item_id: NotRequired[Optional[str]]
    provider_item_id: NotRequired[Optional[str]]
    response_id: NotRequired[Optional[str]]

class WireLiveAdapterObservationAssistantTranscriptDelta(TypedDict, total=False):
    content_index: NotRequired[Optional[int]]
    delta: Required[str]
    delta_id: NotRequired[Optional[str]]
    observation: Required[Literal['assistant_transcript_delta']]
    previous_item_id: NotRequired[Optional[str]]
    provider_item_id: NotRequired[Optional[str]]
    response_id: NotRequired[Optional[str]]

class WireLiveAdapterObservationAssistantAudioChunk(TypedDict, total=False):
    channels: Required[int]
    content_index: NotRequired[Optional[int]]
    data: Required[str]
    item_id: NotRequired[Optional[str]]
    observation: Required[Literal['assistant_audio_chunk']]
    response_id: NotRequired[Optional[str]]
    sample_rate_hz: Required[int]

class WireLiveAdapterObservationAssistantTranscriptFinal(TypedDict, total=False):
    content_index: NotRequired[Optional[int]]
    observation: Required[Literal['assistant_transcript_final']]
    previous_item_id: NotRequired[Optional[str]]
    provider_item_id: Required[str]
    response_id: NotRequired[Optional[str]]
    stop_reason: Required[Literal['end_turn', 'tool_use', 'max_tokens', 'stop_sequence', 'content_filter', 'cancelled', 'refusal', 'pause_turn', 'context_window_exceeded']]
    text: Required[str]
    usage: Required[WireUsage]

class WireLiveAdapterObservationAssistantTranscriptTruncated(TypedDict, total=False):
    content_index: NotRequired[Optional[int]]
    interaction_id: NotRequired[Optional[str]]
    observation: Required[Literal['assistant_transcript_truncated']]
    previous_item_id: NotRequired[Optional[str]]
    provider_item_id: NotRequired[Optional[str]]
    response_id: NotRequired[Optional[str]]
    text: NotRequired[Optional[str]]

class WireLiveAdapterObservationRealtimeTranscript(TypedDict, total=False):
    event: Required[RealtimeTranscriptEvent]
    observation: Required[Literal['realtime_transcript']]

class WireLiveAdapterObservationUserContentCommitted(TypedDict, total=False):
    content_index: Required[int]
    idempotency_key: Required[str]
    item_id: Required[str]
    media_type: Required[str]
    observation: Required[Literal['user_content_committed']]
    previous_item_id: NotRequired[Optional[str]]

class WireLiveAdapterObservationToolCallRequested(TypedDict, total=False):
    arguments: Required[Any]
    observation: Required[Literal['tool_call_requested']]
    provider_call_id: Required[str]
    tool_name: Required[str]

class WireLiveAdapterObservationTurnInterrupted(TypedDict, total=False):
    observation: Required[Literal['turn_interrupted']]
    response_id: NotRequired[Optional[str]]

class WireLiveAdapterObservationTurnCompleted(TypedDict, total=False):
    observation: Required[Literal['turn_completed']]
    response_id: NotRequired[Optional[str]]
    stop_reason: Required[Literal['end_turn', 'tool_use', 'max_tokens', 'stop_sequence', 'content_filter', 'cancelled', 'refusal', 'pause_turn', 'context_window_exceeded']]
    usage: Required[dict[str, Any]]

class WireLiveAdapterObservationStatusChanged(TypedDict, total=False):
    observation: Required[Literal['status_changed']]
    status: Required[WireLiveAdapterStatus]

class WireLiveAdapterObservationError(TypedDict, total=False):
    code: Required[WireLiveAdapterErrorCode]
    message: Required[str]
    observation: Required[Literal['error']]

class WireLiveAdapterObservationCommandRejected(TypedDict, total=False):
    code: Required[WireLiveAdapterErrorCode]
    message: Required[str]
    observation: Required[Literal['command_rejected']]

class WireLiveAdapterObservationUnknown(TypedDict, total=False):
    debug: Required[str]
    observation: Required[Literal['unknown']]

class WireLiveAdapterObservationTurnFailed(TypedDict, total=False):
    failure: Required[WireLiveResponseFailure]
    observation: Required[Literal['turn_failed']]
    response_id: NotRequired[Optional[str]]
    usage: NotRequired[Optional[dict[str, Any]]]

WireLiveAdapterObservation = WireLiveAdapterObservationReady | WireLiveAdapterObservationUserTranscriptFinal | WireLiveAdapterObservationAssistantTextDelta | WireLiveAdapterObservationAssistantTranscriptDelta | WireLiveAdapterObservationAssistantAudioChunk | WireLiveAdapterObservationAssistantTranscriptFinal | WireLiveAdapterObservationAssistantTranscriptTruncated | WireLiveAdapterObservationRealtimeTranscript | WireLiveAdapterObservationUserContentCommitted | WireLiveAdapterObservationToolCallRequested | WireLiveAdapterObservationTurnInterrupted | WireLiveAdapterObservationTurnCompleted | WireLiveAdapterObservationStatusChanged | WireLiveAdapterObservationError | WireLiveAdapterObservationCommandRejected | WireLiveAdapterObservationUnknown | WireLiveAdapterObservationTurnFailed

@dataclass
class RuntimeAcceptResult:
    """Response payload for runtime-backed input submission."""
    outcome_type: Literal['accepted', 'deduplicated', 'rejected']
    existing_id: Optional[str] = None
    input_id: Optional[str] = None
    policy: Optional[Literal['stage', 'queue', 'immediate']] = None
    reason: Optional[str] = None
    state: Optional[dict[str, Any]] = None


@dataclass
class WireInputStateHistoryEntry:
    """Input transition history entry for RPC-facing snapshots."""
    from_: Literal['accepted', 'queued', 'staged', 'applied', 'applied_pending_consumption', 'consumed', 'superseded', 'coalesced', 'abandoned']
    timestamp: str
    to: Literal['accepted', 'queued', 'staged', 'applied', 'applied_pending_consumption', 'consumed', 'superseded', 'coalesced', 'abandoned']
    reason: Optional[str] = None


@dataclass
class WireInputState:
    """RPC-facing input state snapshot.

All fields are typed. Wave B replaced six former `serde_json::Value`
fields with typed projections so the wire carries no untyped carriers."""
    created_at: str
    current_state: Literal['accepted', 'queued', 'staged', 'applied', 'applied_pending_consumption', 'consumed', 'superseded', 'coalesced', 'abandoned']
    input_id: str
    updated_at: str
    attempt_count: Optional[int] = None
    durability: Optional[Literal['durable', 'volatile', 'ephemeral']] = None
    history: Optional[list[WireInputStateHistoryEntry]] = None
    idempotency_key: Optional[str] = None
    last_boundary_sequence: Optional[int] = None
    last_run_id: Optional[str] = None
    persisted_input: Optional[dict[str, Any]] = None
    policy: Optional[Literal['stage', 'queue', 'immediate']] = None
    reconstruction_source: Optional[Literal['live', 'event_store', 'snapshot', 'replay']] = None
    recovery_count: Optional[int] = None
    terminal_outcome: Optional[WireInputTerminalOutcome] = None


@dataclass
class ScheduleListResult:
    """Response payload for schedule/list."""
    schedules: list[Schedule]


@dataclass
class ScheduleOccurrencesResult:
    """Response payload for schedule/occurrences."""
    occurrences: list[dict[str, Any]]


@dataclass
class WireResolvedModelCapabilities:
    """Stable resolved model/session/member capability projection.

This is the UI-facing capability shape for already-resolved identities.
Static catalog entries can expose the same bits, but callers should read
this projection from session/member surfaces when identity can change at
runtime."""
    image_generation: Optional[bool] = None
    image_input: Optional[bool] = None
    image_tool_results: Optional[bool] = None
    inline_video: Optional[bool] = None
    mid_conversation_system_messages: Optional[bool] = None
    realtime: Optional[bool] = None
    vision: Optional[bool] = None
    web_search: Optional[bool] = None


@dataclass
class WireSessionInfo:
    """Canonical session info for wire protocol."""
    created_at: int
    is_active: bool
    message_count: int
    model: str
    provider: str
    session_id: str
    updated_at: int
    labels: Optional[dict[str, str]] = None
    last_assistant_text: Optional[str] = None
    resolved_capabilities: Optional[WireResolvedModelCapabilities] = None
    session_ref: Optional[str] = None


@dataclass
class WireSessionSummary:
    """Canonical session summary for wire protocol."""
    created_at: int
    is_active: bool
    message_count: int
    session_id: str
    total_tokens: int
    updated_at: int
    labels: Optional[dict[str, str]] = None
    session_ref: Optional[str] = None


@dataclass
class ContractVersion:
    """Semantic version for the Meerkat wire contract.

Start at 0.1.0 — allow breaking changes during Phase 1-3 development.
Bump to 1.0.0 when the SDK Builder ships (Phase 5) and external
consumers exist. Before 1.0.0, minor bumps can be breaking."""
    major: int
    minor: int
    patch: int


@dataclass
class CatalogModelEntry:
    """A single model entry in the catalog response."""
    display_name: str
    id: str
    tier: Literal['recommended', 'supported']
    context_window: Optional[int] = None
    max_input_tokens: Optional[int] = None
    max_output_tokens: Optional[int] = None
    profile: Optional[dict[str, Any]] = None
    release_stage: Optional[Literal['stable', 'experimental', 'operator_defined']] = None
    server_id: Optional[str] = None


@dataclass
class ProviderCatalog:
    """Provider-level grouping in the catalog response."""
    default_model_id: str
    models: list[CatalogModelEntry]
    provider: str


@dataclass
class ModelsCatalogResponse:
    """Response for `models/catalog` — the resolved model catalog.

This is **not** a pure compiled-in snapshot. Surfaces build it from the
config-backed `ModelRegistry`, which combines the compiled-in
`meerkat-models` catalog with any config-declared self-hosted aliases
(entries that carry a [`CatalogModelEntry::server_id`]). Two responses for
the same binary can therefore differ when the active config declares
different self-hosted models.

Provider resolution for these entries is exact-catalog-match, not name
prefix inference: an entry's provider is the one recorded for its catalog
id (or its self-hosted alias config), never inferred from a `claude-*` /
`gpt-*` / `gemini-*` name prefix. Uncatalogued model names resolve through
the registry, not by prefix guessing."""
    contract_version: ContractVersion
    providers: list[ProviderCatalog]


@dataclass
class WireModelProfile:
    """Runtime profile for a model — capabilities and parameter schema."""
    model_family: str
    params_schema: Any
    supports_reasoning: bool
    supports_temperature: bool
    supports_thinking: bool
    beta_headers: Optional[list[dict[str, Any]]] = None
    image_generation: Optional[bool] = None
    image_input: Optional[bool] = None
    image_tool_results: Optional[bool] = None
    inline_video: Optional[bool] = None
    realtime: Optional[bool] = None
    reasoning_effort_levels: Optional[list[Literal['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']]] = None
    release_stage: Optional[Literal['stable', 'experimental', 'operator_defined']] = None
    supports_mid_conversation_system_messages: Optional[bool] = None
    supports_web_search: Optional[bool] = None
    vision: Optional[bool] = None


@dataclass
class WireAssistantImageRef:
    """Generated assistant image reference."""
    blob_ref: BlobRef
    height: int
    image_id: AssistantImageId
    media_type: str
    width: int


@dataclass
class WireGenerateImageRequest:
    """Canonical generate_image request payload."""
    count: int
    format: Literal['auto', 'png', 'jpeg', 'webp']
    intent: dict[str, Any]
    quality: Literal['auto', 'low', 'medium', 'high']
    size: dict[str, Any]
    target: dict[str, Any]
    provider_params: Optional[Any] = None


@dataclass
class WireGenerateImageExecutionPlan:
    """Provider-owned image generation execution plan."""
    backend: Literal['hosted_tool', 'provider_api', 'native_model']
    capabilities: dict[str, Any]
    max_count: int
    provider: str
    requires_scoped_override: bool
    provider_plan: Optional[Any] = None


@dataclass
class WireImageGenerationToolResult:
    """Canonical generate_image tool result payload."""
    native_metadata: ProviderImageMetadata
    operation_id: str
    provider_text: dict[str, Any]
    revised_prompt: RevisedPromptDisposition
    terminal: dict[str, Any]
    images: Optional[list[dict[str, Any]]] = None
    warnings: Optional[list[dict[str, Any]]] = None


@dataclass
class WireAuthBindingRef:
    """Wire projection of [`meerkat_core::AuthBindingRef`].

Pure structural shape — no `"realm:binding"` string form. Wave-b deleted
`parse` and `Display` on both the core type and the wire projection so
the colon-joined form cannot travel across wire boundaries."""
    binding: BindingId
    realm: RealmId
    profile: Optional[ProfileId] = None


@dataclass
class WireBackendProfile:
    """Wire projection of [`meerkat_core::BackendProfile`]."""
    backend_kind: str
    id: str
    provider: str
    base_url: Optional[str] = None
    options: Optional[Any] = None
    prompt_cache_applicable: Optional[bool] = None


@dataclass
class WireAuthProfile:
    """Wire projection of [`meerkat_core::AuthProfile`]. Sensitive credential
material is NOT wire-projected; callers that inspect profile metadata use
the server-side `auth.profile.get` RPC or the
`GET /auth/bindings/{binding_id}` REST path; both return typed redacted
shapes. `source_kind` is a
discriminator for the credential-source variant."""
    auth_method: str
    id: str
    provider: str
    source_kind: str


@dataclass
class WireProviderBinding:
    """Wire projection of [`meerkat_core::ProviderBinding`]."""
    auth_profile: str
    backend_profile: str
    id: str
    allow_auth_override: Optional[bool] = None
    credential_account: Optional[str] = None
    default_model: Optional[str] = None
    require_metadata_account: Optional[bool] = None
    require_metadata_workspace: Optional[bool] = None


@dataclass
class WireRealmConnectionSet:
    """Wire projection of [`meerkat_core::RealmConnectionSet`]. Returned
from the `realm/get` / `GET /realm/:id` endpoints."""
    auth_profiles: dict[str, WireAuthProfile]
    backends: dict[str, WireBackendProfile]
    bindings: dict[str, WireProviderBinding]
    realm_id: str
    default_binding: Optional[str] = None


@dataclass
class WireBindingIdentity:
    """Identifies a binding inside a realm on the wire. Shared by every
auth REST response that returns a `{realm_id, binding_id, auth_binding}`
trio. Built from a typed [`meerkat_core::AuthBindingRef`] so the three
fields always agree; the `realm_id`/`binding_id` strings carry the
slug form for wire consumers that key by string."""
    auth_binding: WireAuthBindingRef
    binding_id: str
    realm_id: str


@dataclass
class WireAuthProfileCreated:
    """`POST /auth/profiles` (create) success body."""
    auth_binding: WireAuthBindingRef
    auth_method: str
    binding_id: str
    profile_id: str
    provider: str
    realm_id: str
    stored: bool


@dataclass
class WireAuthProfileDetail:
    """`GET /auth/bindings/{binding_id}` success body."""
    auth_binding: WireAuthBindingRef
    auth_profile: WireAuthProfile
    binding_id: str
    profile_id: str


@dataclass
class WireAuthProfileCleared:
    """`DELETE /auth/bindings/{binding_id}` /
`POST /auth/bindings/{binding_id}/logout` success body."""
    auth_binding: WireAuthBindingRef
    binding_id: str
    cleared: bool
    profile_id: str
    realm_id: str


@dataclass
class WireMcpAuthStatus:
    """`auth/status/get` result for an MCP server target."""
    account_verification: Literal['verified', 'unverified', 'legacy']
    mcp: WireMcpAuthTarget
    phase: Literal['authorized', 'reauth_required'] | Literal['authorization_required']
    account_id: Optional[str] = None
    attempt: Optional[WireMcpAuthAttempt] = None
    expires_at: Optional[str] = None


# `POST /auth/login/start` success body. Host-channel data: the
# authorize URL, state and host attempt handle must never reach an agent,
# tool result, transcript or log.
class WireLoginStartProviderLoginStart(TypedDict, total=False):
    authorize_url: Required[str]
    host_attempt_handle: NotRequired[Optional[str]]
    redirect_uri: Required[str]
    state: Required[str]
    provider: Required[Literal['anthropic', 'openai', 'google', 'copilot']]

class WireLoginStartMcpLoginStart(TypedDict, total=False):
    authorize_url: Required[str]
    host_attempt_handle: NotRequired[Optional[str]]
    redirect_uri: Required[str]
    state: Required[str]
    attempt_ref: NotRequired[Optional[str]]
    disposition: Required[Literal['started', 'joined']]
    mcp: Required[WireMcpAuthTarget]

class WireLoginStartConnectorSlotTarget(TypedDict, total=False):
    authorize_url: Required[str]
    host_attempt_handle: NotRequired[Optional[str]]
    redirect_uri: Required[str]
    state: Required[str]
    connector: Required[WireConnectorSlot]

WireLoginStart = WireLoginStartProviderLoginStart | WireLoginStartMcpLoginStart | WireLoginStartConnectorSlotTarget

# `POST /auth/login/complete` / ready leg of device-code success body.
#
# The optional `state` field distinguishes the flat `POST
# /auth/login/complete` response (no `state` set) from the device-code
# ready leg (`state = "ready"`) which is part of the pending/slow_down/
# access_denied/expired/ready tagged protocol.
class WireLoginReadyProviderLoginReady(TypedDict, total=False):
    expires_at: NotRequired[Optional[str]]
    has_refresh_token: Required[bool]
    scopes: Required[list[str]]
    state: NotRequired[Optional[str]]
    auth_binding: Required[WireAuthBindingRef]
    binding_id: Required[str]
    profile_id: Required[str]
    provider: Required[Literal['anthropic', 'openai', 'google', 'copilot']]
    realm_id: Required[str]

class WireLoginReadyMcpLoginReady(TypedDict, total=False):
    expires_at: NotRequired[Optional[str]]
    has_refresh_token: Required[bool]
    scopes: Required[list[str]]
    state: NotRequired[Optional[str]]
    account_id: NotRequired[Optional[str]]
    account_verification: Required[Literal['verified', 'unverified', 'legacy']]
    mcp: Required[WireMcpAuthTarget]

class WireLoginReadyConnectorLoginReady(TypedDict, total=False):
    expires_at: NotRequired[Optional[str]]
    has_refresh_token: Required[bool]
    scopes: Required[list[str]]
    state: NotRequired[Optional[str]]
    connector: Required[WireConnectorSlot]
    scope_evidence: Required[WireScopeEvidence]
    verified_account: Required[WireConnectorVerifiedAccount]

WireLoginReady = WireLoginReadyProviderLoginReady | WireLoginReadyMcpLoginReady | WireLoginReadyConnectorLoginReady

@dataclass
class WireDeviceStart:
    """`POST /auth/login/device/start` success body."""
    device_code: str
    expires_in: int
    interval: int
    provider: Literal['anthropic', 'openai', 'google', 'copilot']
    user_code: str
    verification_uri: str
    verification_uri_complete: Optional[str] = None


@dataclass
class WireRealmSummary:
    """Realm summary entry returned by `GET /realms`."""
    auth_profile_count: int
    backend_count: int
    binding_count: int
    realm_id: str
    default_binding: Optional[str] = None


@dataclass
class WireRealmList:
    """`GET /realms` success body."""
    realms: list[WireRealmSummary]


@dataclass
class WireAuthProfilesList:
    """`GET /auth/profiles` success body — realm-scoped lists of backend,
auth, and binding profiles."""
    auth_profiles: list[WireAuthProfile]
    backend_profiles: list[WireBackendProfile]
    bindings: list[WireProviderBinding]
    realm_id: str


@dataclass
class WireAuthStatus:
    """Wire projection of the auth-profile status. Returned from
`auth.status.get` / `GET /auth/bindings/{binding_id}/status`."""
    auth_method: str
    profile_id: str
    provider: str
    state: Literal['valid', 'expiring', 'expired', 'reauth_required', 'refresh_failed'] | Literal['released'] | Literal['absent'] | Literal['missing_credential']
    account_id: Optional[str] = None
    expires_at: Optional[str] = None
    last_error: Optional[dict[str, Any]] = None
    last_refresh_at: Optional[str] = None


@dataclass
class WireAuthStatusDetail:
    """`GET /auth/bindings/{binding_id}/status` success body. Richer than
[`WireAuthStatus`] — also carries `realm_id` / `binding_id` /
`auth_binding` / `has_refresh_token` so the caller can key by
binding directly."""
    auth_binding: WireAuthBindingRef
    auth_method: str
    binding_id: str
    has_refresh_token: bool
    profile_id: str
    provider: str
    realm_id: str
    state: Literal['valid', 'expiring', 'expired', 'reauth_required', 'refresh_failed'] | Literal['released'] | Literal['absent'] | Literal['missing_credential']
    account_id: Optional[str] = None
    credential_observation: Optional[Literal['not_observed', 'owner_busy', 'pending', 'denied', 'interaction_required', 'unavailable']] = None
    expires_at: Optional[str] = None
    last_refresh_at: Optional[str] = None


# Stable wire kind for auth errors. Mirrors `meerkat_core::AuthErrorKind`
# on the wire as a normalized string.
class WireAuthErrorMissingSecret(TypedDict, total=False):
    kind: Required[Literal['missing_secret']]

class WireAuthErrorUnsupportedCombination(TypedDict, total=False):
    auth: Required[str]
    backend: Required[str]
    kind: Required[Literal['unsupported_combination']]

class WireAuthErrorMissingRequiredMetadata(TypedDict, total=False):
    field: Required[str]
    kind: Required[Literal['missing_required_metadata']]

class WireAuthErrorWorkspaceMismatch(TypedDict, total=False):
    kind: Required[Literal['workspace_mismatch']]

class WireAuthErrorExpired(TypedDict, total=False):
    kind: Required[Literal['expired']]

class WireAuthErrorStaleCredential(TypedDict, total=False):
    kind: Required[Literal['stale_credential']]

class WireAuthErrorRefreshRequired(TypedDict, total=False):
    kind: Required[Literal['refresh_required']]

class WireAuthErrorLeaseAbsent(TypedDict, total=False):
    kind: Required[Literal['lease_absent']]

class WireAuthErrorUserReauthRequired(TypedDict, total=False):
    kind: Required[Literal['user_reauth_required']]

class WireAuthErrorRefreshFailed(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['refresh_failed']]

class WireAuthErrorResolveRequired(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['resolve_required']]

class WireAuthErrorInteractiveLoginRequired(TypedDict, total=False):
    kind: Required[Literal['interactive_login_required']]

class WireAuthErrorHostOwnedUnavailable(TypedDict, total=False):
    kind: Required[Literal['host_owned_unavailable']]

class WireAuthErrorIo(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['io']]

class WireAuthErrorOther(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['other']]

class WireAuthErrorCredentialAccessDenied(TypedDict, total=False):
    kind: Required[Literal['credential_access_denied']]

class WireAuthErrorCredentialInteractionRequired(TypedDict, total=False):
    kind: Required[Literal['credential_interaction_required']]

class WireAuthErrorCredentialAccessPending(TypedDict, total=False):
    kind: Required[Literal['credential_access_pending']]

class WireAuthErrorCredentialStoreUnavailable(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['credential_store_unavailable']]

class WireAuthErrorSourceUnavailable(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['source_unavailable']]

WireAuthError = WireAuthErrorMissingSecret | WireAuthErrorUnsupportedCombination | WireAuthErrorMissingRequiredMetadata | WireAuthErrorWorkspaceMismatch | WireAuthErrorExpired | WireAuthErrorStaleCredential | WireAuthErrorRefreshRequired | WireAuthErrorLeaseAbsent | WireAuthErrorUserReauthRequired | WireAuthErrorRefreshFailed | WireAuthErrorResolveRequired | WireAuthErrorInteractiveLoginRequired | WireAuthErrorHostOwnedUnavailable | WireAuthErrorIo | WireAuthErrorOther | WireAuthErrorCredentialAccessDenied | WireAuthErrorCredentialInteractionRequired | WireAuthErrorCredentialAccessPending | WireAuthErrorCredentialStoreUnavailable | WireAuthErrorSourceUnavailable

# Wire-safe content block (no `source_path` — internal only).
class WireContentBlockText(TypedDict, total=False):
    text: Required[str]
    type: Required[Literal['text']]

class WireContentBlockImageInline(TypedDict, total=False):
    media_type: Required[str]
    type: Required[Literal['image']]
    data: Required[str]
    source: Required[Literal['inline']]

class WireContentBlockImageBlob(TypedDict, total=False):
    media_type: Required[str]
    type: Required[Literal['image']]
    blob_id: Required[str]
    source: Required[Literal['blob']]

class WireContentBlockVideoInline(TypedDict, total=False):
    duration_ms: Required[int]
    media_type: Required[str]
    type: Required[Literal['video']]
    data: Required[str]
    source: Required[Literal['inline']]

class WireContentBlockVideoUri(TypedDict, total=False):
    duration_ms: Required[int]
    media_type: Required[str]
    type: Required[Literal['video']]
    source: Required[Literal['uri']]
    uri: Required[str]

class WireContentBlockStructured(TypedDict, total=False):
    data: Required[Any]
    type: Required[Literal['structured']]

class WireContentBlockUnknown(TypedDict, total=False):
    type: Required[Literal['unknown']]

WireContentBlock = WireContentBlockText | WireContentBlockImageInline | WireContentBlockImageBlob | WireContentBlockVideoInline | WireContentBlockVideoUri | WireContentBlockStructured | WireContentBlockUnknown

# Wire-safe content input (mirrors `ContentInput`).
WireContentInput = str | list[WireContentBlock]

# Supported LLM providers.
#
# `JsonSchema` is derived unconditionally (schemars is a non-optional
# meerkat-core dependency): config-owned types such as
# [`crate::config::CustomModelConfig`] embed the typed provider directly and
# derive their schemas without the `schema` feature.
Provider = Literal['anthropic', 'openai', 'gemini', 'self_hosted', 'other']

# Server-resolved opaque handle for a mob member.
#
# Encodes `{mob_id, agent_identity}` as a single base64url-encoded token
# that callers treat as opaque. The server resolves the current
# `AgentRuntimeId` and fence token against the live mob roster on every
# dispatch — clients never reason about `generation` or `fence_token`
# directly.
#
# Use [`WireMemberRef::encode`] to produce a token and
# [`WireMemberRef::decode`] inside an RPC handler to recover the
# `(mob_id, agent_identity)` pair before resolving against the runtime.
WireMemberRef = str

# Mob RPC helper wire type for WireMobBackendKind.
WireMobBackendKind = Literal['session', 'external']

# Profile fields that win over durable session metadata on resume.
#
# Wire twin of `meerkat_mob::ResumeOverrideField`; closed snake_case
# vocabulary, parsed fail-closed at the wire boundary.
WireMobResumeOverrideField = Literal['model', 'provider', 'provider_params', 'reasoning_effort']

# Runtime binding for spawn requests.
#
# First step toward identity-first mobs. Carries backend-specific binding
# details at spawn time. `External` requires typed process identity; callers
# do not supply raw comms peer IDs.
class WireRuntimeBindingSession(TypedDict, total=False):
    kind: Required[Literal['session']]

class WireRuntimeBindingExternal(TypedDict, total=False):
    address: Required[str]
    bootstrap_token: NotRequired[Optional[BridgeBootstrapToken]]
    identity: Required[WireTrustedPeerIdentity]
    kind: Required[Literal['external']]

WireRuntimeBinding = WireRuntimeBindingSession | WireRuntimeBindingExternal

# How a mob member should be launched by `mob/spawn`.
class WireMemberLaunchModeFresh(TypedDict, total=False):
    mode: Required[Literal['fresh']]

class WireMemberLaunchModeResume(TypedDict, total=False):
    bridge_session_id: Required[str]
    mode: Required[Literal['resume']]

class WireMemberLaunchModeFork(TypedDict, total=False):
    fork_context: NotRequired[WireForkContext]
    mode: Required[Literal['fork']]
    source_member_id: Required[str]

WireMemberLaunchMode = WireMemberLaunchModeFresh | WireMemberLaunchModeResume | WireMemberLaunchModeFork

# Conversation history scope used when forking a mob member.
class WireForkContextFullHistory(TypedDict, total=False):
    type: Required[Literal['full_history']]

class WireForkContextLastMessages(TypedDict, total=False):
    count: Required[int]
    type: Required[Literal['last_messages']]

WireForkContext = WireForkContextFullHistory | WireForkContextLastMessages

# Public tool access policy for a spawned member or delegated session fork.
class WireToolAccessPolicyInherit(TypedDict, total=False):
    type: Required[Literal['inherit']]

class WireToolAccessPolicyAllowList(TypedDict, total=False):
    type: Required[Literal['allow_list']]
    value: Required[list[str]]

class WireToolAccessPolicyDenyList(TypedDict, total=False):
    type: Required[Literal['deny_list']]
    value: Required[list[str]]

class WireToolAccessPolicyReadOnly(TypedDict, total=False):
    type: Required[Literal['read_only']]

WireToolAccessPolicy = WireToolAccessPolicyInherit | WireToolAccessPolicyAllowList | WireToolAccessPolicyDenyList | WireToolAccessPolicyReadOnly

# Pre-resolved tool filter inherited by a spawned mob member.
WireToolFilter = Literal['All'] | dict[str, list[str]]

# Mob RPC helper wire type for WireMemberState.
WireMemberState = Any

# Execution status mirroring `meerkat_mob::runtime::MobMemberStatus`.
WireMobMemberStatus = Literal['active', 'retiring', 'broken', 'completed', 'unknown']

# Why the runtime refused a member's durability reload.
class WireMemberReloadRefusalRepairBlocked(TypedDict, total=False):
    evidence_digest: NotRequired[Optional[str]]
    kind: Required[Literal['repair_blocked']]
    reason: Required[str]

class WireMemberReloadRefusalUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

WireMemberReloadRefusal = WireMemberReloadRefusalRepairBlocked | WireMemberReloadRefusalUnknown

# Mob RPC helper wire type for WireMobRuntimeMode.
WireMobRuntimeMode = Literal['autonomous_host', 'turn_driven']

# Whether a spawned member's kickoff phases are told to its wired peers:
# `kickoff_notices` of `mob/spawn` and of a `mob/spawn_many` spec.
#
# The host states it per spawn. It is recorded with the member, and the
# member's respawn keeps it. The kickoff itself is the same for both
# values: the first message runs once, also after a process death, and the
# member's own status holds the phase.
WireMobKickoffNotices = Literal['wired_peers', 'off']

# Typed failure cause for one failed `mob/spawn_many` member row.
MobSpawnManyFailureCause = Literal['profile_not_found', 'member_not_found', 'member_already_exists', 'not_externally_addressable', 'invalid_transition', 'wiring_error', 'bridge_command_rejected', 'member_restore_failed', 'kickoff_wait_timed_out', 'ready_wait_timed_out', 'definition_error', 'flow_not_found', 'flow_failed', 'run_not_found', 'run_canceled', 'flow_turn_timed_out', 'frame_depth_limit_exceeded', 'frame_atomic_persistence_unavailable', 'spec_revision_conflict', 'schema_validation', 'insufficient_targets', 'topology_violation', 'bridge_delivery_rejected', 'supervisor_escalation', 'unsupported_for_mode', 'missing_member_capability', 'reset_barrier', 'storage_error', 'session_error', 'comms_error', 'callback_pending', 'stale_fence_token', 'stale_event_cursor', 'work_not_found', 'internal']

# Typed status for one `mob/spawn_many` row.
MobSpawnManyResultStatus = Literal['spawned', 'failed']

# Typed payload for one `mob/spawn_many` row.
MobSpawnManyResultPayload = MobSpawnManySpawnedResult | MobSpawnManyFailedResult

# What a release of a member did to the member ([`MobReleaseMemberResult`]).
# A closed set.
MobReleaseOutcome = Literal['released', 'nothing_to_release', 'stale']

# Why a release did not record that the host keeps the member's mob
# ([`MobKeepNotRecorded`]). A closed set.
MobKeepNotRecordedReason = Literal['record_failed', 'record_outcome_unknown', 'lifecycle_quiesce_open', 'mob_not_running']

# Mob RPC helper wire type for MobCollectionPolicyInput.
class MobCollectionPolicyInputAll(TypedDict, total=False):
    type: Required[Literal['all']]

class MobCollectionPolicyInputAny(TypedDict, total=False):
    type: Required[Literal['any']]

class MobCollectionPolicyInputQuorum(TypedDict, total=False):
    n: Required[int]
    type: Required[Literal['quorum']]

MobCollectionPolicyInput = MobCollectionPolicyInputAll | MobCollectionPolicyInputAny | MobCollectionPolicyInputQuorum

# Mob RPC helper wire type for MobConditionExprInput.
class MobConditionExprInputEq(TypedDict, total=False):
    op: Required[Literal['eq']]
    path: Required[str]
    value: Required[Any]

class MobConditionExprInputIn(TypedDict, total=False):
    op: Required[Literal['in']]
    path: Required[str]
    values: Required[list[Any]]

class MobConditionExprInputGt(TypedDict, total=False):
    op: Required[Literal['gt']]
    path: Required[str]
    value: Required[Any]

class MobConditionExprInputLt(TypedDict, total=False):
    op: Required[Literal['lt']]
    path: Required[str]
    value: Required[Any]

class MobConditionExprInputAnd(TypedDict, total=False):
    exprs: Required[list[MobConditionExprInput]]
    op: Required[Literal['and']]

class MobConditionExprInputOr(TypedDict, total=False):
    exprs: Required[list[MobConditionExprInput]]
    op: Required[Literal['or']]

class MobConditionExprInputNot(TypedDict, total=False):
    expr: Required[MobConditionExprInput]
    op: Required[Literal['not']]

MobConditionExprInput = MobConditionExprInputEq | MobConditionExprInputIn | MobConditionExprInputGt | MobConditionExprInputLt | MobConditionExprInputAnd | MobConditionExprInputOr | MobConditionExprInputNot

# Mob RPC helper wire type for MobDependencyModeInput.
MobDependencyModeInput = Literal['all', 'any']

# Mob RPC helper wire type for MobDispatchModeInput.
MobDispatchModeInput = Literal['fan_out', 'one_to_one', 'fan_in']

# Authored tolerance for a flow node's failure.
#
# `Escalate` (the default) classifies the enclosing frame Failed when the node
# fails. `Continue` keeps the recorded node/step failure but lets the frame
# classify on the remaining nodes.
MobFlowNodeFailurePolicyInput = Literal['escalate', 'continue']

# Mob RPC helper wire type for MobFlowNodeInput.
class MobFlowNodeInputStep(TypedDict, total=False):
    branch: NotRequired[Optional[str]]
    depends_on: NotRequired[list[str]]
    depends_on_mode: NotRequired[MobDependencyModeInput]
    failure_policy: NotRequired[MobFlowNodeFailurePolicyInput]
    kind: Required[Literal['step']]
    step_id: Required[str]

class MobFlowNodeInputRepeatUntil(TypedDict, total=False):
    body: Required[MobFrameSpecInput]
    depends_on: NotRequired[list[str]]
    depends_on_mode: NotRequired[MobDependencyModeInput]
    failure_policy: NotRequired[MobFlowNodeFailurePolicyInput]
    kind: Required[Literal['repeat_until']]
    loop_id: Required[str]
    max_iterations: Required[int]
    until: Required[MobConditionExprInput]

MobFlowNodeInput = MobFlowNodeInputStep | MobFlowNodeInputRepeatUntil

# Mob RPC helper wire type for MobPolicyModeInput.
MobPolicyModeInput = Literal['advisory', 'strict']

# Profile binding input: either an inline profile or a realm profile reference.
#
# Not `Eq`: `Inline(MobProfileInput)` transitively carries float provider
# params (`temperature`, `top_p`) so `Eq` cannot be derived without
# losing fidelity.
MobProfileBindingInput = dict[str, str] | MobProfileInput

# Mob RPC helper wire type for MobSkillSourceInput.
class MobSkillSourceInputInline(TypedDict, total=False):
    content: Required[str]
    source: Required[Literal['inline']]

class MobSkillSourceInputPath(TypedDict, total=False):
    path: Required[str]
    source: Required[Literal['path']]

MobSkillSourceInput = MobSkillSourceInputInline | MobSkillSourceInputPath

# Mob RPC helper wire type for MobSpawnPolicyInput.
class MobSpawnPolicyInputNone(TypedDict, total=False):
    mode: Required[Literal['none']]

class MobSpawnPolicyInputAuto(TypedDict, total=False):
    mode: Required[Literal['auto']]
    profile_map: Required[dict[str, str]]

MobSpawnPolicyInput = MobSpawnPolicyInputNone | MobSpawnPolicyInputAuto

# Explicit step output format. Omitting `output_format` on a step is
# meaningful — the definition layer resolves a schema-aware default (`json`
# when the step declares `expected_schema_ref`, `text` otherwise) — so the
# wire shape keeps "omitted" representable instead of baking in a default.
MobStepOutputFormatInput = Literal['json', 'text']

# Closed wire stage for a per-identity `mob/reconcile` failure.
WireMobReconcileStage = Literal['spawn', 'retire']

# Opaque host reference: the host's canonical comms `PeerId` string.
WireHostRef = str

# Host bind lifecycle phase as recorded by the controlling machine.
WireHostBindPhase = Literal['requested', 'bound']

# Who attests a remotely-served projection (§7/§20): `HostClaimed` facts
# are only what the owning host reports; `ControllingHostVerified` facts
# were checked against controlling-machine records.
WireProjectionProvenance = Literal['host_claimed', 'controlling_host_verified']

# Observer-computed reachability class (§7.5). A projection from typed
# bridge/pump outcomes — never a membership fact, and a DIFFERENT fact
# from the bridge's own `BridgePeerConnectivity`.
WireReachability = Literal['reachable', 'stale', 'unreachable', 'unknown']

# Merged vocabulary of resources that cannot cross hosts (A4).
#
# No `ScheduleTools` kind (DEC-6): A3-final permits schedule tools on
# remote members, so no producer for that kind can exist — the wire and
# machine vocabularies agree on these six.
WireNonPortableResourceKind = Literal['rust_bundles', 'per_spawn_external_tools', 'mob_default_external_tools', 'default_llm_client_override', 'host_surface_mcp_allowlist', 'workgraph_tools']

# Why a member status read carries no observation of the member's session
# view.
WireMemberPreviewUnavailable = Literal['observation_deadline', 'read_failed', 'session_absent', 'not_observed_while_retiring', 'store_refused']

# The member registration hook call that refused a restored member's
# registration.
WireMemberRegistrationHookCall = Literal['select_destination', 'select_agent_mandate', 'prepare_member_surface', 'verify_member_surface']

# Delivery status of a keyed member send. `stranded` is final and means the
# content was never admitted: resend it under a new key. A `pending` that
# survives a gateway restart is not proof of loss; do not resend it under a
# new key.
class WireContinuationStatusPending(TypedDict, total=False):
    state: Required[Literal['pending']]

class WireContinuationStatusAdmitted(TypedDict, total=False):
    input_id: Required[str]
    session_id: Required[str]
    state: Required[Literal['admitted']]

class WireContinuationStatusStranded(TypedDict, total=False):
    state: Required[Literal['stranded']]

class WireContinuationStatusRefused(TypedDict, total=False):
    reason: Required[str]
    state: Required[Literal['refused']]

WireContinuationStatus = WireContinuationStatusPending | WireContinuationStatusAdmitted | WireContinuationStatusStranded | WireContinuationStatusRefused

# Which startup restore of a member's custody a mob start deferred. The
# vocabulary may grow: a reader surfaces a restore it does not know
# instead of refusing it.
WireMemberCustodyRestore = Literal['startup_binding', 'cleanup_delivery']

# The cause a deferred member custody restore last met. The vocabulary
# may grow: a reader surfaces a cause it does not know instead of
# refusing it.
WireMemberCustodyDeferralCause = Literal['served_elsewhere', 'hosting_unavailable', 'durable_tail_unprovable', 'store_unavailable', 'store_unreadable']

# Why a persisted mob store is quarantined. The vocabulary may grow: a
# reader surfaces a class it does not know instead of refusing it.
WireMobQuarantineClass = Literal['store_unavailable', 'store_unreadable', 'resume_refused']

# How a `mob/restore_retry` ended. A re-attempt that fails answers the
# `mob_quarantined` refusal instead.
WireMobRestoreRetryOutcome = Literal['restored', 'held', 'settled', 'not_quarantined']

# Where a mob stands, as `mob/standing` answers it. The first six words
# are a served mob's, from what its actor observed; the others say why
# the mob is not served, and none of them means idle. Two of the first
# six are also given without counts from the host's own record of a
# mob that has no actor to ask: see `finished` and `stopped`. Only
# `idle` says idle: a quiet running mob whose evidence was not all read
# reads `unknown`. The vocabulary may grow: a reader keeps a word it
# does not know and treats it as unknown, never as idle.
WireMobStanding = Literal['busy'] | Literal['idle'] | Literal['finished'] | Literal['closed'] | Literal['stopped'] | Literal['unknown'] | Literal['unloading'] | Literal['held'] | Literal['quarantined'] | Literal['dormant'] | Literal['loading'] | Literal['changed'] | Literal['set_incomplete'] | Literal['absent'] | str

# How a mob finished (`completed`, `destroyed`) or why its admission
# closed (every other word). The vocabulary may grow: a reader keeps a
# word it does not know.
WireMobStandingReason = Literal['completed'] | Literal['destroyed'] | Literal['idle_close'] | Literal['last_owner_released'] | Literal['stand_down'] | Literal['shutdown'] | Literal['durability_fail_stop'] | Literal['actor_lost'] | Literal['dispatch_failed'] | str

# One piece of evidence an observation of a quiet mob could not read,
# could not validate or found lost, so that it answers `unknown`
# instead of idle. An `unknown` an observation gives names at least
# one. The vocabulary may grow: a reader keeps a cause it does not
# know.
WireMobUnknownCause = Literal['no_runtime_adapter'] | Literal['members_placed'] | Literal['sessions_not_readable'] | Literal['member_inbox_unread'] | Literal['peer_delivery_unconfirmed'] | Literal['unstable'] | Literal['member_work_unvalidated'] | Literal['detached_work_lost'] | Literal['aborted_task_left_work'] | Literal['session_exit_unread'] | Literal['live_channel_unread'] | Literal['remote_turn_intents_unread'] | Literal['previous_attachment_cleanup'] | Literal['inputs_owed_to_no_registration'] | Literal['scan_not_run'] | Literal['owned_mob_members_unread'] | Literal['member_operation_missing'] | Literal['observation_timed_out'] | Literal['observation_failed'] | Literal['members_not_visible'] | str

# Why a job's cancel was requested, where the request named a cause.
# The vocabulary may grow: a reader keeps a word it does not know.
WireJobCancelCause = Literal['origin_session_archived'] | str

# Whether a `mob/member_inbox` answer may leave something out because
# of who asked. It is said from the caller alone, never from whether
# something was left out. The vocabulary may grow: a reader keeps a word
# it does not know and never reads it as `complete`.
WireMemberInboxCompleteness = Literal['complete'] | Literal['may_be_incomplete'] | str

# Why a part of a `mob/member_inbox` answer was not read. The vocabulary
# may grow: a reader keeps a word it does not know; the part is still
# not read.
WireMemberInboxUnreadCause = Literal['member_not_built'] | Literal['no_comms_runtime'] | Literal['comms_read_failed'] | Literal['no_runtime_adapter'] | Literal['runtime_read_failed'] | Literal['not_read'] | str

# What kind of item a member's comms queue holds or handed off. The
# vocabulary may grow: a reader keeps a word it does not know.
WireMemberInboxItemKind = Literal['message'] | Literal['request'] | Literal['response'] | Literal['ack'] | Literal['plain_event'] | str

# Who sent a row of a `mob/member_inbox` answer. A kind this version does
# not know reads as `not_known`.
class WireMemberInboxSenderMember(TypedDict, total=False):
    agent_identity: Required[str]
    kind: Required[Literal['member']]

class WireMemberInboxSenderPeer(TypedDict, total=False):
    display_name: NotRequired[Optional[str]]
    kind: Required[Literal['peer']]
    peer_id: Required[str]

class WireMemberInboxSenderNoPeer(TypedDict, total=False):
    kind: Required[Literal['no_peer']]

class WireMemberInboxSenderNotKnown(TypedDict, total=False):
    kind: Required[Literal['not_known']]

WireMemberInboxSender = WireMemberInboxSenderMember | WireMemberInboxSenderPeer | WireMemberInboxSenderNoPeer | WireMemberInboxSenderNotKnown

# How an item left the member's comms queue. A `by` this version does not
# know reads as `not_known`.
class WireMemberInboxDeliveredOutcomeRuntime(TypedDict, total=False):
    answer: Required[str]
    by: Required[Literal['runtime']]

class WireMemberInboxDeliveredOutcomeControl(TypedDict, total=False):
    by: Required[Literal['control']]

class WireMemberInboxDeliveredOutcomeNotKnown(TypedDict, total=False):
    by: Required[Literal['not_known']]

WireMemberInboxDeliveredOutcome = WireMemberInboxDeliveredOutcomeRuntime | WireMemberInboxDeliveredOutcomeControl | WireMemberInboxDeliveredOutcomeNotKnown

# The queued items of a `mob/member_inbox` answer: observed, not
# observed with its cause, or hidden.
class WireMemberInboxQueuedPartObserved(TypedDict, total=False):
    state: Required[Literal['observed']]
    value: Required[list[WireMemberInboxQueuedRow]]

class WireMemberInboxQueuedPartNotObserved(TypedDict, total=False):
    cause: Required[WireMemberInboxUnreadCause]
    state: Required[Literal['not_observed']]

class WireMemberInboxQueuedPartHidden(TypedDict, total=False):
    state: Required[Literal['hidden']]

WireMemberInboxQueuedPart = WireMemberInboxQueuedPartObserved | WireMemberInboxQueuedPartNotObserved | WireMemberInboxQueuedPartHidden

# A list of admitted inputs of a `mob/member_inbox` answer (waiting,
# running or ended): observed, not observed with its cause, or hidden.
class WireMemberInboxInputsPartObserved(TypedDict, total=False):
    state: Required[Literal['observed']]
    value: Required[list[WireMemberInboxInputRow]]

class WireMemberInboxInputsPartNotObserved(TypedDict, total=False):
    cause: Required[WireMemberInboxUnreadCause]
    state: Required[Literal['not_observed']]

class WireMemberInboxInputsPartHidden(TypedDict, total=False):
    state: Required[Literal['hidden']]

WireMemberInboxInputsPart = WireMemberInboxInputsPartObserved | WireMemberInboxInputsPartNotObserved | WireMemberInboxInputsPartHidden

# The kept hand-offs of a `mob/member_inbox` answer: observed, not
# observed with its cause, or hidden.
class WireMemberInboxDeliveredPartObserved(TypedDict, total=False):
    state: Required[Literal['observed']]
    value: Required[list[WireMemberInboxDeliveredRow]]

class WireMemberInboxDeliveredPartNotObserved(TypedDict, total=False):
    cause: Required[WireMemberInboxUnreadCause]
    state: Required[Literal['not_observed']]

class WireMemberInboxDeliveredPartHidden(TypedDict, total=False):
    state: Required[Literal['hidden']]

WireMemberInboxDeliveredPart = WireMemberInboxDeliveredPartObserved | WireMemberInboxDeliveredPartNotObserved | WireMemberInboxDeliveredPartHidden

# A count of a `mob/member_inbox` answer: observed, not observed with
# its cause, or hidden.
class WireMemberInboxCountPartObserved(TypedDict, total=False):
    state: Required[Literal['observed']]
    value: Required[int]

class WireMemberInboxCountPartNotObserved(TypedDict, total=False):
    cause: Required[WireMemberInboxUnreadCause]
    state: Required[Literal['not_observed']]

class WireMemberInboxCountPartHidden(TypedDict, total=False):
    state: Required[Literal['hidden']]

WireMemberInboxCountPart = WireMemberInboxCountPartObserved | WireMemberInboxCountPartNotObserved | WireMemberInboxCountPartHidden

# Lifecycle status of a flow run on the wire. Mirrors
# `meerkat_mob::MobRunStatus` so consumers branch on a closed type rather than
# re-deriving meaning from a free-form status string.
WireMobRunStatus = Literal['pending', 'running', 'completed', 'failed', 'canceled']

# How a usage number in [`WireMobRunAccounting`] was attributed.
#
# A closed vocabulary rather than a doc comment because the difference is
# load-bearing for an auditor: nothing in the mob run projection records
# per-run token usage, so these numbers come from the members' bridge
# sessions.
WireMobRunUsageAttribution = Literal['session_cumulative']

# Mob RPC helper wire type for WireWorkExecutionLifecyclePhase.
WireWorkExecutionLifecyclePhase = Literal['absent', 'launch_requested', 'launch_uncertain', 'launch_quarantined', 'running', 'evidence_projection_requested', 'failure_evidence_projection_requested', 'cancellation_evidence_projection_requested', 'launch_failure_evidence_projection_requested', 'work_closure_requested', 'flow_failed', 'flow_canceled', 'evidence_projected', 'work_closed', 'launch_failed']

# Tri-state peer-connectivity projection for `mob/member_status`.
#
# Distinguishes "connectivity is not applicable to this member" (no bridge
# session backs the member) from "the live probe timed out" (the answer is
# transiently unknown) from a resolved connectivity snapshot. The legacy
# `Option<MobPeerConnectivitySnapshot>` projection collapsed both the
# not-applicable and timed-out cases into `None`, laundering a transient
# probe fault into the same shape as a structurally-absent binding.
class WirePeerConnectivityNotApplicable(TypedDict, total=False):
    status: Required[Literal['not_applicable']]

class WirePeerConnectivityProbeTimedOut(TypedDict, total=False):
    status: Required[Literal['probe_timed_out']]

class WirePeerConnectivityKnown(TypedDict, total=False):
    snapshot: Required[WirePeerConnectivitySnapshot]
    status: Required[Literal['known']]

WirePeerConnectivity = WirePeerConnectivityNotApplicable | WirePeerConnectivityProbeTimedOut | WirePeerConnectivityKnown

# Marker discriminant for the host binding descriptor file.
WireHostBindingDescriptorKind = Literal['host']

# Live-channel control verbs. `Truncate` mirrors `LiveTruncateParams`
# minus `channel_id` (carried by the payload).
class BridgeLiveControlVerbCommitInput(TypedDict, total=False):
    verb: Required[Literal['commit_input']]

class BridgeLiveControlVerbInterrupt(TypedDict, total=False):
    verb: Required[Literal['interrupt']]

class BridgeLiveControlVerbTruncate(TypedDict, total=False):
    audio_played_ms: Required[int]
    content_index: Required[int]
    item_id: Required[str]
    verb: Required[Literal['truncate']]

class BridgeLiveControlVerbRefresh(TypedDict, total=False):
    verb: Required[Literal['refresh']]

BridgeLiveControlVerb = BridgeLiveControlVerbCommitInput | BridgeLiveControlVerbInterrupt | BridgeLiveControlVerbTruncate | BridgeLiveControlVerbRefresh

# Per-verb result of `ControlMemberLiveChannel` — mirrors the typed
# statuses the local live command results carry.
class BridgeLiveControlOutcomeCommitInput(TypedDict, total=False):
    status: Required[LiveCommitInputStatus]
    verb: Required[Literal['commit_input']]

class BridgeLiveControlOutcomeInterrupt(TypedDict, total=False):
    status: Required[LiveInterruptStatus]
    verb: Required[Literal['interrupt']]

class BridgeLiveControlOutcomeTruncate(TypedDict, total=False):
    status: Required[LiveTruncateStatus]
    verb: Required[Literal['truncate']]

class BridgeLiveControlOutcomeRefresh(TypedDict, total=False):
    status: Required[LiveRefreshStatus]
    verb: Required[Literal['refresh']]

BridgeLiveControlOutcome = BridgeLiveControlOutcomeCommitInput | BridgeLiveControlOutcomeInterrupt | BridgeLiveControlOutcomeTruncate | BridgeLiveControlOutcomeRefresh

# Mob RPC helper wire type for ApplicationToolPolicyBinding.
class ApplicationToolPolicyBindingUnmanaged(TypedDict, total=False):
    kind: Required[Literal['unmanaged']]

class ApplicationToolPolicyBindingInherit(TypedDict, total=False):
    kind: Required[Literal['inherit']]

class ApplicationToolPolicyBindingProvider(TypedDict, total=False):
    kind: Required[Literal['provider']]
    policy_id: Required[str]
    provider_id: Required[str]

ApplicationToolPolicyBinding = ApplicationToolPolicyBindingUnmanaged | ApplicationToolPolicyBindingInherit | ApplicationToolPolicyBindingProvider

# Caller intent for a tool category.
#
# Distinguishes "no opinion / didn't exist" (`Inherit`) from explicit
# `Enable` / `Disable` so that resumed sessions don't freeze tool
# availability at the capabilities of the Meerkat version that created them.
#
# **Dogma §10:** Inherit, disable, and set are different facts.
ToolCategoryOverride = Literal['inherit', 'enable', 'disable']

# Mob RPC helper wire type for WireCallbackToolSetDeclaration.
class WireCallbackToolSetDeclarationInherit(TypedDict, total=False):
    kind: Required[Literal['inherit']]

class WireCallbackToolSetDeclarationSet(TypedDict, total=False):
    kind: Required[Literal['set']]
    tools: Required[list[WireDesiredLocalCallbackTool]]

WireCallbackToolSetDeclaration = WireCallbackToolSetDeclarationInherit | WireCallbackToolSetDeclarationSet

# Mob RPC helper wire type for WireMemberToolAccessConstraint.
class WireMemberToolAccessConstraintAllowNames(TypedDict, total=False):
    kind: Required[Literal['allow_names']]
    names: Required[list[str]]

class WireMemberToolAccessConstraintDenyNames(TypedDict, total=False):
    kind: Required[Literal['deny_names']]
    names: Required[list[str]]

class WireMemberToolAccessConstraintReadOnly(TypedDict, total=False):
    kind: Required[Literal['read_only']]

WireMemberToolAccessConstraint = WireMemberToolAccessConstraintAllowNames | WireMemberToolAccessConstraintDenyNames | WireMemberToolAccessConstraintReadOnly

# Mob RPC helper wire type for WireMemberToolAccessDeclaration.
class WireMemberToolAccessDeclarationInherit(TypedDict, total=False):
    kind: Required[Literal['inherit']]

class WireMemberToolAccessDeclarationUnrestricted(TypedDict, total=False):
    kind: Required[Literal['unrestricted']]

class WireMemberToolAccessDeclarationConstraints(TypedDict, total=False):
    constraints: Required[list[WireMemberToolAccessConstraint]]
    kind: Required[Literal['constraints']]

WireMemberToolAccessDeclaration = WireMemberToolAccessDeclarationInherit | WireMemberToolAccessDeclarationUnrestricted | WireMemberToolAccessDeclarationConstraints

# Mob RPC helper wire type for WireIdentityConvergenceMode.
class WireIdentityConvergenceModeDrain(TypedDict, total=False):
    kind: Required[Literal['drain']]
    max_wait_ms: Required[int]

class WireIdentityConvergenceModeCancelActive(TypedDict, total=False):
    kind: Required[Literal['cancel_active']]

WireIdentityConvergenceMode = WireIdentityConvergenceModeDrain | WireIdentityConvergenceModeCancelActive

# Mob RPC helper wire type for WireIdentityAdoptionPrecondition.
WireIdentityAdoptionPrecondition = Literal['expected_absent']

# Mob RPC helper wire type for WireDesiredSessionAuthorityPolicy.
WireDesiredSessionAuthorityPolicy = Literal['require_existing']

# Mob RPC helper wire type for WireDesiredExecution.
class WireDesiredExecutionControllingSession(TypedDict, total=False):
    execution: Required[Literal['controlling_session']]

class WireDesiredExecutionAnyBoundHostSession(TypedDict, total=False):
    execution: Required[Literal['any_bound_host_session']]

class WireDesiredExecutionPlacedSession(TypedDict, total=False):
    execution: Required[Literal['placed_session']]
    host_id: Required[str]

class WireDesiredExecutionExternal(TypedDict, total=False):
    address: Required[str]
    execution: Required[Literal['external']]
    identity: Required[WireTrustedPeerIdentity]

WireDesiredExecution = WireDesiredExecutionControllingSession | WireDesiredExecutionAnyBoundHostSession | WireDesiredExecutionPlacedSession | WireDesiredExecutionExternal

# Mob RPC helper wire type for WireIdentityAdoptionOutcome.
class WireIdentityAdoptionOutcomeAdopted(TypedDict, total=False):
    desired_revision: Required[int]
    outcome: Required[Literal['adopted']]

class WireIdentityAdoptionOutcomePreconditionConflict(TypedDict, total=False):
    actual_revision: Required[int]
    outcome: Required[Literal['precondition_conflict']]

class WireIdentityAdoptionOutcomeRequestConflict(TypedDict, total=False):
    outcome: Required[Literal['request_conflict']]
    request_id: Required[str]

WireIdentityAdoptionOutcome = WireIdentityAdoptionOutcomeAdopted | WireIdentityAdoptionOutcomePreconditionConflict | WireIdentityAdoptionOutcomeRequestConflict

# Mob RPC helper wire type for WireIdentityConvergenceCondition.
WireIdentityConvergenceCondition = Literal['pending', 'reconciling', 'converged', 'backoff', 'repair_blocked', 'quarantined', 'tombstoned', 'suspended', 'drain_blocked']

# Mob RPC helper wire type for WireIdentityReconcileDecision.
WireIdentityReconcileDecision = Literal['backoff', 'repair_blocked', 'acquire_lease', 'await_lease', 'close_member_admission', 'await_member_drain', 'drain_blocked', 'cancel_active_member', 'seal_retirement_proven', 'seal_session_creation_consumed', 'ensure_session_authority', 'ensure_runtime_registration', 'await_external_binding_ceremony', 'ensure_external_binding_receipt', 'ensure_external_binding', 'ensure_member_materialization', 'ensure_initial_delivery_receipt', 'ensure_initial_delivery', 'await_initial_delivery', 'reconcile_wiring', 'retire_member_materialization', 'retire_runtime_registration', 'release_session_authority', 'converged', 'tombstoned', 'quarantined']

# Mob RPC helper wire type for WireMemberToolCommitOutcome.
class WireMemberToolCommitOutcomeCommitted(TypedDict, total=False):
    desired_revision: Required[int]
    outcome: Required[Literal['committed']]

class WireMemberToolCommitOutcomeNoChange(TypedDict, total=False):
    desired_revision: Required[int]
    outcome: Required[Literal['no_change']]

class WireMemberToolCommitOutcomeRevisionConflict(TypedDict, total=False):
    actual: Required[int]
    expected: Required[int]
    outcome: Required[Literal['revision_conflict']]

class WireMemberToolCommitOutcomeRequestConflict(TypedDict, total=False):
    outcome: Required[Literal['request_conflict']]
    request_id: Required[str]

class WireMemberToolCommitOutcomeMemberAbsent(TypedDict, total=False):
    outcome: Required[Literal['member_absent']]

class WireMemberToolCommitOutcomeInvalidDeclaration(TypedDict, total=False):
    outcome: Required[Literal['invalid_declaration']]
    reason: Required[str]

WireMemberToolCommitOutcome = WireMemberToolCommitOutcomeCommitted | WireMemberToolCommitOutcomeNoChange | WireMemberToolCommitOutcomeRevisionConflict | WireMemberToolCommitOutcomeRequestConflict | WireMemberToolCommitOutcomeMemberAbsent | WireMemberToolCommitOutcomeInvalidDeclaration

# Mob RPC helper wire type for WireIdentityConvergenceResolutionOutcome.
class WireIdentityConvergenceResolutionOutcomeResolved(TypedDict, total=False):
    active_revision: Required[int]
    desired_revision: Required[int]
    outcome: Required[Literal['resolved']]

class WireIdentityConvergenceResolutionOutcomeDesiredRevisionConflict(TypedDict, total=False):
    actual: Required[int]
    expected: Required[int]
    outcome: Required[Literal['desired_revision_conflict']]

class WireIdentityConvergenceResolutionOutcomeActiveRevisionConflict(TypedDict, total=False):
    actual: Required[int]
    expected: Required[int]
    outcome: Required[Literal['active_revision_conflict']]

class WireIdentityConvergenceResolutionOutcomeNotBlocked(TypedDict, total=False):
    outcome: Required[Literal['not_blocked']]

class WireIdentityConvergenceResolutionOutcomeMemberAbsent(TypedDict, total=False):
    outcome: Required[Literal['member_absent']]

class WireIdentityConvergenceResolutionOutcomeRequestConflict(TypedDict, total=False):
    outcome: Required[Literal['request_conflict']]
    request_id: Required[str]

WireIdentityConvergenceResolutionOutcome = WireIdentityConvergenceResolutionOutcomeResolved | WireIdentityConvergenceResolutionOutcomeDesiredRevisionConflict | WireIdentityConvergenceResolutionOutcomeActiveRevisionConflict | WireIdentityConvergenceResolutionOutcomeNotBlocked | WireIdentityConvergenceResolutionOutcomeMemberAbsent | WireIdentityConvergenceResolutionOutcomeRequestConflict

# Opaque slug identifying a binding inside a realm.
BindingId = str

# Mob RPC helper wire type for ModelFallbackTrigger.
ModelFallbackTrigger = Literal['capacity', 'provider_unavailable', 'transport', 'empty_output']

# A Meerkat-native JSON schema.
MeerkatSchema = Any

# Portable MCP server declaration (A10).
#
# Mirrors `meerkat_core::mcp_config` transports MINUS the secret-bearing
# value maps: stdio `env` and HTTP `headers` are structurally absent; only
# the required key/header NAMES travel, satisfied member-host-side.
class PortableMcpDeclStdio(TypedDict, total=False):
    access: NotRequired[Optional[dict[str, list[str]]]]
    args: NotRequired[list[str]]
    command: Required[str]
    connect_timeout_secs: NotRequired[Optional[int]]
    required_env_keys: NotRequired[list[str]]
    tool_names: NotRequired[dict[str, str]]
    transport: Required[Literal['stdio']]

class PortableMcpDeclHttp(TypedDict, total=False):
    access: NotRequired[Optional[dict[str, list[str]]]]
    connect_timeout_secs: NotRequired[Optional[int]]
    http_transport: NotRequired[Optional[McpHttpTransport]]
    oauth_account: NotRequired[Optional[str]]
    required_header_names: NotRequired[list[str]]
    tool_names: NotRequired[dict[str, str]]
    transport: Required[Literal['http']]
    url: Required[str]

PortableMcpDecl = PortableMcpDeclStdio | PortableMcpDeclHttp

# Resolved system prompt for the member build. `Inherit` is
# unrepresentable (R3): the controlling host resolves inheritance before
# the spec is minted, so the member host never guesses.
class PortableSystemPromptSet(TypedDict, total=False):
    prompt: Required[Literal['set']]
    text: Required[str]

class PortableSystemPromptDisable(TypedDict, total=False):
    prompt: Required[Literal['disable']]

PortableSystemPrompt = PortableSystemPromptSet | PortableSystemPromptDisable

# Opaque slug identifying an auth profile override on a connection.
ProfileId = str

# Opaque slug identifying a realm.
RealmId = str

# Compatibility mode for provider lowering.
SchemaCompat = Literal['lossy', 'strict']

# Schema format versions supported by Meerkat.
SchemaFormat = Literal['meerkat_v1']

# Mob RPC helper wire type for WireAnthropicCacheControlPolicy.
WireAnthropicCacheControlPolicy = Literal['disabled', 'automatic', 'system_prefix', 'system_and_conversation']

# Mob RPC helper wire type for WireAnthropicCacheTtl.
WireAnthropicCacheTtl = Literal['5m', '1h']

# Mob RPC helper wire type for WireAnthropicCompactionConfig.
class WireAnthropicCompactionConfigAuto(TypedDict, total=False):
    kind: Required[Literal['auto']]

class WireAnthropicCompactionConfigCustom(TypedDict, total=False):
    edit: Required[Any]
    kind: Required[Literal['custom']]

WireAnthropicCompactionConfig = WireAnthropicCompactionConfigAuto | WireAnthropicCompactionConfigCustom

# Mob RPC helper wire type for WireAnthropicContextWindow.
WireAnthropicContextWindow = Literal['one_megabyte']

# Mob RPC helper wire type for WireAnthropicEffort.
WireAnthropicEffort = Literal['low', 'medium', 'high', 'max', 'xhigh']

# Mob RPC helper wire type for WireAnthropicInferenceGeo.
class WireAnthropicInferenceGeoUs(TypedDict, total=False):
    kind: Required[Literal['us']]

class WireAnthropicInferenceGeoGlobal(TypedDict, total=False):
    kind: Required[Literal['global']]

class WireAnthropicInferenceGeoOther(TypedDict, total=False):
    kind: Required[Literal['other']]
    region: Required[str]

WireAnthropicInferenceGeo = WireAnthropicInferenceGeoUs | WireAnthropicInferenceGeoGlobal | WireAnthropicInferenceGeoOther

# Mob RPC helper wire type for WireAnthropicThinkingConfig.
class WireAnthropicThinkingConfigAdaptive(TypedDict, total=False):
    type: Required[Literal['adaptive']]

class WireAnthropicThinkingConfigEnabled(TypedDict, total=False):
    budget_tokens: Required[int]
    type: Required[Literal['enabled']]

class WireAnthropicThinkingConfigBetweenTools(TypedDict, total=False):
    type: Required[Literal['between_tools']]

class WireAnthropicThinkingConfigDisabled(TypedDict, total=False):
    type: Required[Literal['disabled']]

WireAnthropicThinkingConfig = WireAnthropicThinkingConfigAdaptive | WireAnthropicThinkingConfigEnabled | WireAnthropicThinkingConfigBetweenTools | WireAnthropicThinkingConfigDisabled

# Mob RPC helper wire type for WireGeminiThinkingLevel.
WireGeminiThinkingLevel = Literal['minimal', 'low', 'medium', 'high']

# Opaque JSON carried as its serialized string form (the
# `OpaqueProviderBody` precedent, transparent flavor).
#
# Used where the wire must ferry surface JSON through the bridge `Eq`
# chain: `serde_json::Value` is not `Eq`, and `RawValue` cannot decode
# through `serde_json::from_value` (which [`decode_bridge_command`] and
# every Value-based consumer rely on). Equality is byte equality of the
# stored string — producers serialize exactly once via
# [`WireOpaqueJson::from_value`].
WireOpaqueJson = str

# Mob RPC helper wire type for WireOpenAiPromptCacheMode.
WireOpenAiPromptCacheMode = Literal['implicit', 'explicit']

# Mob RPC helper wire type for WireOpenAiPromptCacheRetention.
WireOpenAiPromptCacheRetention = Literal['in_memory', '24h']

# Mob RPC helper wire type for WireOpenAiPromptCacheTtl.
WireOpenAiPromptCacheTtl = Literal['30m', '12h']

# Mob RPC helper wire type for WireOpenAiReasoningContext.
WireOpenAiReasoningContext = Literal['auto', 'current_turn', 'all_turns']

# Mob RPC helper wire type for WireOpenAiReasoningMode.
WireOpenAiReasoningMode = Literal['standard', 'pro']

# Mob RPC helper wire type for WireOpenAiTextVerbosity.
WireOpenAiTextVerbosity = Literal['low', 'medium', 'high']

# Typed wire projection of [`meerkat_core::lifecycle::run_primitive::ProviderTag`].
class WireProviderTagAnthropic(TypedDict, total=False):
    cache_control: NotRequired[Optional[WireAnthropicCacheControlPolicy]]
    cache_ttl: NotRequired[Optional[WireAnthropicCacheTtl]]
    compaction: NotRequired[Optional[WireAnthropicCompactionConfig]]
    context: NotRequired[Optional[WireAnthropicContextWindow]]
    effort: NotRequired[Optional[WireAnthropicEffort]]
    inference_geo: NotRequired[Optional[WireAnthropicInferenceGeo]]
    provider: Required[Literal['anthropic']]
    structured_output: NotRequired[Optional[OutputSchema]]
    supports_temperature_override: NotRequired[Optional[bool]]
    thinking: NotRequired[Optional[WireAnthropicThinkingConfig]]
    thinking_budget_tokens: NotRequired[Optional[int]]
    top_k: NotRequired[Optional[int]]
    web_search: NotRequired[Any]

class WireProviderTagOpenAi(TypedDict, total=False):
    chat_template_kwargs: NotRequired[Any]
    frequency_penalty: NotRequired[Optional[float]]
    presence_penalty: NotRequired[Optional[float]]
    prompt_cache_enabled: NotRequired[Optional[bool]]
    prompt_cache_key: NotRequired[Optional[str]]
    prompt_cache_options: NotRequired[Optional[WireOpenAiPromptCacheOptions]]
    prompt_cache_retention: NotRequired[Optional[WireOpenAiPromptCacheRetention]]
    provider: Required[Literal['open_ai']]
    reasoning: NotRequired[Any]
    reasoning_context: NotRequired[Optional[WireOpenAiReasoningContext]]
    reasoning_effort: NotRequired[Optional[WireReasoningEffort]]
    reasoning_mode: NotRequired[Optional[WireOpenAiReasoningMode]]
    seed: NotRequired[Optional[int]]
    store: NotRequired[Optional[bool]]
    structured_output: NotRequired[Optional[OutputSchema]]
    supports_reasoning_override: NotRequired[Optional[bool]]
    supports_temperature_override: NotRequired[Optional[bool]]
    text_verbosity: NotRequired[Optional[WireOpenAiTextVerbosity]]
    thinking: NotRequired[Any]
    web_search: NotRequired[Any]

class WireProviderTagGemini(TypedDict, total=False):
    cached_content_name: NotRequired[Optional[str]]
    candidate_count: NotRequired[Optional[int]]
    google_search: NotRequired[Any]
    provider: Required[Literal['gemini']]
    structured_output: NotRequired[Optional[OutputSchema]]
    thinking: NotRequired[Optional[WireGeminiThinkingConfig]]
    thinking_budget: NotRequired[Optional[int]]
    thinking_level: NotRequired[Optional[WireGeminiThinkingLevel]]
    top_k: NotRequired[Optional[int]]
    top_p: NotRequired[Optional[float]]

class WireProviderTagUnknown(TypedDict, total=False):
    bag: Required[StructuredProviderExtension]
    provider: Required[Literal['unknown']]

WireProviderTag = WireProviderTagAnthropic | WireProviderTagOpenAi | WireProviderTagGemini | WireProviderTagUnknown

# Typed wire projection of [`meerkat_core::lifecycle::run_primitive::ReasoningEffort`].
WireReasoningEffort = Literal['none', 'low', 'medium', 'high', 'xhigh', 'max']

# Typed wire projection of [`meerkat_core::lifecycle::run_primitive::ReasoningMode`].
WireReasoningMode = Literal['emit', 'silent', 'off']

# Mob RPC helper wire type for WireResolvedToolAccessPolicy.
class WireResolvedToolAccessPolicyAllowList(TypedDict, total=False):
    type: Required[Literal['allow_list']]
    value: Required[list[str]]

class WireResolvedToolAccessPolicyDenyList(TypedDict, total=False):
    type: Required[Literal['deny_list']]
    value: Required[list[str]]

class WireResolvedToolAccessPolicyReadOnly(TypedDict, total=False):
    type: Required[Literal['read_only']]

class WireResolvedToolAccessPolicyConstraints(TypedDict, total=False):
    type: Required[Literal['constraints']]
    value: Required[list[WireToolAccessConstraint]]

WireResolvedToolAccessPolicy = WireResolvedToolAccessPolicyAllowList | WireResolvedToolAccessPolicyDenyList | WireResolvedToolAccessPolicyReadOnly | WireResolvedToolAccessPolicyConstraints

# Resolved tool access policy — mirrors `WireToolAccessPolicy`'s
# allow/deny shape exactly, with `Inherit` structurally absent (O3).
class WireToolAccessConstraintAllowNames(TypedDict, total=False):
    type: Required[Literal['allow_names']]
    value: Required[list[str]]

class WireToolAccessConstraintDenyNames(TypedDict, total=False):
    type: Required[Literal['deny_names']]
    value: Required[list[str]]

class WireToolAccessConstraintReadOnly(TypedDict, total=False):
    type: Required[Literal['read_only']]

WireToolAccessConstraint = WireToolAccessConstraintAllowNames | WireToolAccessConstraintDenyNames | WireToolAccessConstraintReadOnly

# WorkGraph RPC helper wire type for AttentionDelegatedAuthority.
AttentionDelegatedAuthority = Literal['add_evidence', 'close_own_review_item', 'request_closure', 'close_if_policy_allows']

# Whether the host's witness carries the ledger: the machine's answer for
# the ledger's values and the witness's, or the witness's own word that
# this moment is not settled yet.
AttentionContinuityVerdict = Literal['carried'] | Literal['not_carried'] | Literal['store_written_past'] | Literal['announcement_outstanding'] | str

# Whether a start can be made in this store at all: the ledger's own
# counts, the witness's, and the machine's verdict over the two. The host
# keeps the witness outside the state the ledger lives in, so that a copy
# of that state put back is told from an ordinary restart. The tag
# `continuity` says which answer it is.
class AttentionContinuityViewNoHead(TypedDict, total=False):
    continuity: Required[Literal['no_head']]

class AttentionContinuityViewRead(TypedDict, total=False):
    continuity: Required[Literal['read']]
    enrolled: Required[bool]
    ledger_epoch: Required[int]
    ledger_resolutions: Required[int]
    ledger_starts: Required[int]
    verdict: Required[AttentionContinuityVerdict]
    witness: Required[AttentionWitnessView]

class AttentionContinuityViewUnanswered(TypedDict, total=False):
    continuity: Required[Literal['unanswered']]

# The variants this SDK knows. A later host may send another: its
# parser keeps an object whose tag it does not know as it came.
AttentionContinuityView = AttentionContinuityViewNoHead | AttentionContinuityViewRead | AttentionContinuityViewUnanswered

# Whether the ledger's evidence carries the row, as the machine judged it.
AttentionLedgerEvidence = Literal['carried'] | Literal['not_carried'] | Literal['not_judged'] | str

# What the host's continuity witness holds for the ledger, as the store
# handle behind this service read it. The tag `witness` says which answer
# it is.
class AttentionWitnessViewNotHeld(TypedDict, total=False):
    witness: Required[Literal['not_held']]

class AttentionWitnessViewHeld(TypedDict, total=False):
    epoch: Required[int]
    names_ledger: Required[bool]
    resolutions: Required[int]
    starts: Required[int]
    witness: Required[Literal['held']]

# The variants this SDK knows. A later host may send another: its
# parser keeps an object whose tag it does not know as it came.
AttentionWitnessView = AttentionWitnessViewNotHeld | AttentionWitnessViewHeld

# Who made the write a record's marked revision stands for. A mark is
# recorded only for a write whose commit names its writer and whose
# writer is not the binding's own target (another member that pursues
# the item is another for this record): nobody is called "another"
# without a name. The tag `writer` says which answer it is.
class AttentionMarkedByViewNotMarked(TypedDict, total=False):
    writer: Required[Literal['not_marked']]

class AttentionMarkedByViewMember(TypedDict, total=False):
    owner: Required[WorkOwnerKey]
    writer: Required[Literal['member']]

class AttentionMarkedByViewHostOperator(TypedDict, total=False):
    principal: Required[str]
    writer: Required[Literal['host_operator']]

# The variants this SDK knows. A later host may send another: its
# parser keeps an object whose tag it does not know as it came.
AttentionMarkedByView = AttentionMarkedByViewNotMarked | AttentionMarkedByViewMember | AttentionMarkedByViewHostOperator

# Where a host's newest start-time pass stands for one binding. The tag
# `pass` says which answer it is.
class AttentionStartPassNotRun(TypedDict, total=False):
    pass_: Required[Literal['not_run']]
    reason: Required[AttentionStartPassNotRunReason]

class AttentionStartPassInProgress(TypedDict, total=False):
    pass_: Required[Literal['in_progress']]
    pass_id: Required[str]
    started_at: Required[str]

class AttentionStartPassComplete(TypedDict, total=False):
    decision: Required[AttentionStartPassDecision]
    ended_at: Required[str]
    pass_: Required[Literal['complete']]
    pass_id: Required[str]
    started_at: Required[str]

class AttentionStartPassUnanswered(TypedDict, total=False):
    pass_: Required[Literal['unanswered']]

# The variants this SDK knows. A later host may send another: its
# parser keeps an object whose tag it does not know as it came.
AttentionStartPass = AttentionStartPassNotRun | AttentionStartPassInProgress | AttentionStartPassComplete | AttentionStartPassUnanswered

# What a completed pass decided for one binding: the answer the pass's one
# turn-start entry gave for it, as it was given. The tag `kind` says which
# decision it is. A host records the entry's answer here and translates
# nothing; the machine's verdicts and the store's refusals keep their own
# values.
class AttentionStartPassDecisionNotAsked(TypedDict, total=False):
    kind: Required[Literal['not_asked']]

class AttentionStartPassDecisionOptedOut(TypedDict, total=False):
    kind: Required[Literal['opted_out']]

class AttentionStartPassDecisionHandedOver(TypedDict, total=False):
    kind: Required[Literal['handed_over']]
    starts: Required[int]

class AttentionStartPassDecisionHandOverRefused(TypedDict, total=False):
    kind: Required[Literal['hand_over_refused']]
    starts: Required[int]
    withdrawn: Required[bool]

class AttentionStartPassDecisionHandOverFailed(TypedDict, total=False):
    kind: Required[Literal['hand_over_failed']]
    starts: Required[int]

class AttentionStartPassDecisionUpToDate(TypedDict, total=False):
    kind: Required[Literal['up_to_date']]

class AttentionStartPassDecisionAlreadyStarted(TypedDict, total=False):
    kind: Required[Literal['already_started']]
    starts: NotRequired[Optional[int]]

class AttentionStartPassDecisionClaimLost(TypedDict, total=False):
    kind: Required[Literal['claim_lost']]

class AttentionStartPassDecisionNotActive(TypedDict, total=False):
    kind: Required[Literal['not_active']]

class AttentionStartPassDecisionNoRecord(TypedDict, total=False):
    kind: Required[Literal['no_record']]

class AttentionStartPassDecisionUntrusted(TypedDict, total=False):
    kind: Required[Literal['untrusted']]

class AttentionStartPassDecisionUnresolved(TypedDict, total=False):
    kind: Required[Literal['unresolved']]

class AttentionStartPassDecisionEndedIncomplete(TypedDict, total=False):
    kind: Required[Literal['ended_incomplete']]

class AttentionStartPassDecisionOfferRefused(TypedDict, total=False):
    kind: Required[Literal['offer_refused']]

class AttentionStartPassDecisionExchangeLimit(TypedDict, total=False):
    kind: Required[Literal['exchange_limit']]
    limit: Required[int]
    starts: Required[int]

class AttentionStartPassDecisionContinuityNotCarried(TypedDict, total=False):
    kind: Required[Literal['continuity_not_carried']]

class AttentionStartPassDecisionStoreWrittenPastTheLedger(TypedDict, total=False):
    kind: Required[Literal['store_written_past_the_ledger']]

class AttentionStartPassDecisionNoLedger(TypedDict, total=False):
    kind: Required[Literal['no_ledger']]

class AttentionStartPassDecisionUnknownLedgerVersion(TypedDict, total=False):
    kind: Required[Literal['unknown_ledger_version']]
    version: Required[int]

class AttentionStartPassDecisionUnreadableRow(TypedDict, total=False):
    kind: Required[Literal['unreadable_row']]

class AttentionStartPassDecisionStaleRow(TypedDict, total=False):
    kind: Required[Literal['stale_row']]

class AttentionStartPassDecisionContinuityWitnessFailed(TypedDict, total=False):
    kind: Required[Literal['continuity_witness_failed']]

class AttentionStartPassDecisionWitnessNotHeld(TypedDict, total=False):
    kind: Required[Literal['witness_not_held']]

class AttentionStartPassDecisionCommitNotKnown(TypedDict, total=False):
    kind: Required[Literal['commit_not_known']]

class AttentionStartPassDecisionStoreError(TypedDict, total=False):
    kind: Required[Literal['store_error']]

# The variants this SDK knows. A later host may send another: its
# parser keeps an object whose tag it does not know as it came.
AttentionStartPassDecision = AttentionStartPassDecisionNotAsked | AttentionStartPassDecisionOptedOut | AttentionStartPassDecisionHandedOver | AttentionStartPassDecisionHandOverRefused | AttentionStartPassDecisionHandOverFailed | AttentionStartPassDecisionUpToDate | AttentionStartPassDecisionAlreadyStarted | AttentionStartPassDecisionClaimLost | AttentionStartPassDecisionNotActive | AttentionStartPassDecisionNoRecord | AttentionStartPassDecisionUntrusted | AttentionStartPassDecisionUnresolved | AttentionStartPassDecisionEndedIncomplete | AttentionStartPassDecisionOfferRefused | AttentionStartPassDecisionExchangeLimit | AttentionStartPassDecisionContinuityNotCarried | AttentionStartPassDecisionStoreWrittenPastTheLedger | AttentionStartPassDecisionNoLedger | AttentionStartPassDecisionUnknownLedgerVersion | AttentionStartPassDecisionUnreadableRow | AttentionStartPassDecisionStaleRow | AttentionStartPassDecisionContinuityWitnessFailed | AttentionStartPassDecisionWitnessNotHeld | AttentionStartPassDecisionCommitNotKnown | AttentionStartPassDecisionStoreError

# Why no start-time pass has run for a binding's realm and namespace.
AttentionStartPassNotRunReason = Literal['no_pass_began'] | Literal['host_does_not_act'] | str

# The machine's answer to the host's switch for one binding. Starting
# attention turns is opt-in: a host says so in its configuration, and the
# lifecycle machine is handed that statement as it is. This is what the
# machine made of it for the binding, whether or not the store has a
# ledger.
AttentionTurnStarts = Literal['opted_out'] | Literal['opted_in'] | Literal['not_active'] | Literal['unanswered'] | str

# The value of a binding's weighing record, as the ledger row holds it.
AttentionWeighingRecordValue = Literal['no_record'] | Literal['never_weighed'] | Literal['baselined'] | Literal['weighed'] | Literal['started'] | Literal['unresolved'] | Literal['ended_incomplete'] | str

# The machine's verdict over the row, the item's revision and the item's
# claim, in the store's reading at the store's clock. It is what a turn
# start offered at that moment would have met; it starts nothing.
AttentionWeighingVerdictValue = Literal['no_record'] | Literal['owed'] | Literal['up_to_date'] | Literal['not_active'] | Literal['started'] | Literal['claim_lost'] | Literal['claim_changed'] | Literal['untrusted'] | Literal['unresolved'] | Literal['opted_out'] | Literal['continuity_not_carried'] | Literal['ended_incomplete'] | str

# What the attention weighing ledger answered for one binding. The tag
# `ledger` says which answer it is; only `row` carries a record.
class AttentionWeighingViewNoLedger(TypedDict, total=False):
    ledger: Required[Literal['no_ledger']]

class AttentionWeighingViewUnknownLedgerVersion(TypedDict, total=False):
    ledger: Required[Literal['unknown_ledger_version']]
    version: Required[int]

class AttentionWeighingViewEarlierLedgerVersion(TypedDict, total=False):
    ledger: Required[Literal['earlier_ledger_version']]
    version: Required[int]

class AttentionWeighingViewUnreadableLedger(TypedDict, total=False):
    ledger: Required[Literal['unreadable_ledger']]

class AttentionWeighingViewNoRow(TypedDict, total=False):
    ledger: Required[Literal['no_row']]

class AttentionWeighingViewUnreadableRow(TypedDict, total=False):
    ledger: Required[Literal['unreadable_row']]

class AttentionWeighingViewRow(TypedDict, total=False):
    evidence: Required[AttentionLedgerEvidence]
    incomplete_end_starts: Required[int]
    item_revision: Required[int]
    ledger: Required[Literal['row']]
    marked_by: Required[AttentionMarkedByView]
    marked_item_revision: Required[int]
    reconciliations: Required[list[AttentionReconciliationView]]
    record: Required[AttentionWeighingRecordValue]
    row_revision: Required[int]
    started_claimed_at_utc_ms: Required[int]
    started_over_item_revision: Required[int]
    started_over_record: Required[AttentionWeighingRecordValue]
    starts: Required[int]
    verdict: Required[AttentionWeighingVerdictValue]

class AttentionWeighingViewUnanswered(TypedDict, total=False):
    ledger: Required[Literal['unanswered']]

# The variants this SDK knows. A later host may send another: its
# parser keeps an object whose tag it does not know as it came.
AttentionWeighingView = AttentionWeighingViewNoLedger | AttentionWeighingViewUnknownLedgerVersion | AttentionWeighingViewEarlierLedgerVersion | AttentionWeighingViewUnreadableLedger | AttentionWeighingViewNoRow | AttentionWeighingViewUnreadableRow | AttentionWeighingViewRow | AttentionWeighingViewUnanswered

# WorkGraph RPC helper wire type for GoalAttentionTarget.
class GoalAttentionTargetSession(TypedDict, total=False):
    kind: Required[Literal['session']]
    session_id: Required[str]

class GoalAttentionTargetOwner(TypedDict, total=False):
    kind: Required[Literal['owner']]
    owner_key: Required[WorkOwnerKey]

GoalAttentionTarget = GoalAttentionTargetSession | GoalAttentionTargetOwner

# WorkGraph RPC helper wire type for WorkAttentionMode.
WorkAttentionMode = Literal['pursue', 'coordinate', 'review', 'falsify', 'judge', 'observe']

# WorkGraph RPC helper wire type for WorkAttentionStatus.
class WorkAttentionStatusActive(TypedDict, total=False):
    state: Required[Literal['active']]

class WorkAttentionStatusPaused(TypedDict, total=False):
    state: Required[Literal['paused']]
    until: NotRequired[Optional[str]]

class WorkAttentionStatusSuperseded(TypedDict, total=False):
    state: Required[Literal['superseded']]

class WorkAttentionStatusStopped(TypedDict, total=False):
    state: Required[Literal['stopped']]

WorkAttentionStatus = WorkAttentionStatusActive | WorkAttentionStatusPaused | WorkAttentionStatusSuperseded | WorkAttentionStatusStopped

# WorkGraph RPC helper wire type for WorkAttentionTarget.
class WorkAttentionTargetSession(TypedDict, total=False):
    kind: Required[Literal['session']]
    session_id: Required[str]

class WorkAttentionTargetLoweredOwner(TypedDict, total=False):
    kind: Required[Literal['lowered_owner']]
    owner_key: Required[WorkOwnerKey]

WorkAttentionTarget = WorkAttentionTargetSession | WorkAttentionTargetLoweredOwner

# WorkGraph RPC helper wire type for WorkCompletionPolicy.
class WorkCompletionPolicySelfAttest(TypedDict, total=False):
    kind: Required[Literal['self_attest']]

class WorkCompletionPolicyHostConfirmed(TypedDict, total=False):
    kind: Required[Literal['host_confirmed']]

class WorkCompletionPolicyPrincipalConfirmed(TypedDict, total=False):
    kind: Required[Literal['principal_confirmed']]

class WorkCompletionPolicySupervisor(TypedDict, total=False):
    kind: Required[Literal['supervisor']]
    owner_key: Required[WorkOwnerKey]

class WorkCompletionPolicyReviewerQuorum(TypedDict, total=False):
    kind: Required[Literal['reviewer_quorum']]
    threshold: Required[int]

WorkCompletionPolicy = WorkCompletionPolicySelfAttest | WorkCompletionPolicyHostConfirmed | WorkCompletionPolicyPrincipalConfirmed | WorkCompletionPolicySupervisor | WorkCompletionPolicyReviewerQuorum

# The other side's party in a declared exchange, as an opaque reference.
#
# Core never resolves it, never treats it as a local owner and never
# derives a permission from it. The host supplies it from its
# declaration.
WorkCounterpartPartyRef = str

# WorkGraph RPC helper wire type for WorkEdgeKind.
WorkEdgeKind = Literal['blocks', 'parent', 'related', 'supersedes', 'derived_from']

# Typed classification of confirmation evidence.
#
# This is the canonical signal the `WorkGraphLifecycleMachine` consumes to
# decide completion-policy satisfaction. The producer
# (`confirmation_evidence_for_policy`) sets this field; the raw
# [`WorkEvidenceRef::kind`] string remains only as opaque provenance/display
# and is never re-read to classify evidence for the satisfaction decision.
WorkEvidenceKind = Literal['host_confirmation', 'principal_confirmation', 'supervisor_confirmation', 'reviewer_confirmation'] | Literal['self_attest']

# Name of one host-declared exchange between two mobs.
#
# The host declares exchanges; this id only selects a declared row and
# grants nothing by itself. An agent may name one; whether the bound
# actor may use it is the host's check. Limited to ASCII letters,
# digits, `.`, `_` and `-`, so a party's canonical key stays
# unambiguous.
WorkExchangeId = str

# WorkGraph RPC helper wire type for WorkGraphEventKind.
WorkGraphEventKind = Literal['created', 'updated', 'readiness_observed', 'claimed', 'released', 'blocked', 'unblocked', 'closed', 'linked', 'evidence_added', 'attention_created', 'attention_updated', 'execution_bound', 'execution_transitioned']

# A work order refusal as a caller may see it: `code` is the stable error
# code string and the fields beside it are that refusal's own.
#
# The code set is closed: an SDK rejects a code it does not know and never
# reads it as another.
class WireWorkOrderRefusalActorRequired(TypedDict, total=False):
    code: Required[Literal['actor_required']]

class WireWorkOrderRefusalNotIntendedAcceptor(TypedDict, total=False):
    code: Required[Literal['not_intended_acceptor']]

class WireWorkOrderRefusalNotOfferer(TypedDict, total=False):
    code: Required[Literal['not_offerer']]

class WireWorkOrderRefusalNotHolder(TypedDict, total=False):
    code: Required[Literal['not_holder']]
    holder: Required[WorkOrderParty]
    order_id: Required[str]

class WireWorkOrderRefusalStaleOrderVersion(TypedDict, total=False):
    code: Required[Literal['stale_order_version']]
    current: Required[int]
    expected: Required[int]
    order_id: Required[str]

class WireWorkOrderRefusalOrderStateMismatch(TypedDict, total=False):
    code: Required[Literal['order_state_mismatch']]
    holder: NotRequired[Optional[WorkOrderParty]]
    order_id: Required[str]
    state: Required[WorkOrderState]
    version: Required[int]

class WireWorkOrderRefusalOfferExpired(TypedDict, total=False):
    code: Required[Literal['offer_expired']]
    expired_at: Required[str]
    order_id: Required[str]

class WireWorkOrderRefusalItemRevisionMoved(TypedDict, total=False):
    code: Required[Literal['item_revision_moved']]
    current: Required[int]
    item_id: Required[str]
    pinned: Required[int]

class WireWorkOrderRefusalOldOwnerMismatch(TypedDict, total=False):
    code: Required[Literal['old_owner_mismatch']]
    item_id: Required[str]

class WireWorkOrderRefusalOldOwnerLeaseExpired(TypedDict, total=False):
    code: Required[Literal['old_owner_lease_expired']]
    item_id: Required[str]

class WireWorkOrderRefusalItemNotTransferable(TypedDict, total=False):
    code: Required[Literal['item_not_transferable']]
    item_id: Required[str]
    status: Required[WorkStatus]

class WireWorkOrderRefusalAcceptorNotSeated(TypedDict, total=False):
    code: Required[Literal['acceptor_not_seated']]

class WireWorkOrderRefusalParentNotHeld(TypedDict, total=False):
    code: Required[Literal['parent_not_held']]
    item_id: Required[str]

class WireWorkOrderRefusalOrderPending(TypedDict, total=False):
    code: Required[Literal['order_pending']]
    item_id: Required[str]
    order_id: Required[str]

class WireWorkOrderRefusalOrderHeld(TypedDict, total=False):
    code: Required[Literal['order_held']]
    item_id: Required[str]
    order_id: Required[str]

class WireWorkOrderRefusalOrderCloseRequired(TypedDict, total=False):
    code: Required[Literal['order_close_required']]
    item_id: Required[str]
    order_id: Required[str]

class WireWorkOrderRefusalEvidenceRequired(TypedDict, total=False):
    code: Required[Literal['evidence_required']]

class WireWorkOrderRefusalEvidenceUnknown(TypedDict, total=False):
    code: Required[Literal['evidence_unknown']]
    evidence_id: Required[str]

class WireWorkOrderRefusalAttentionTargetOccupied(TypedDict, total=False):
    code: Required[Literal['attention_target_occupied']]

class WireWorkOrderRefusalAuthorityNotLive(TypedDict, total=False):
    code: Required[Literal['authority_not_live']]

class WireWorkOrderRefusalAuthorityFenceUnsupported(TypedDict, total=False):
    code: Required[Literal['authority_fence_unsupported']]

class WireWorkOrderRefusalProtocolUnsupported(TypedDict, total=False):
    code: Required[Literal['protocol_unsupported']]
    offered: Required[int]
    supported: Required[int]

class WireWorkOrderRefusalCustodyStaysLocal(TypedDict, total=False):
    code: Required[Literal['custody_stays_local']]

class WireWorkOrderRefusalCounterpartDecides(TypedDict, total=False):
    code: Required[Literal['counterpart_decides']]
    order_id: Required[str]

class WireWorkOrderRefusalOrderNotFound(TypedDict, total=False):
    code: Required[Literal['order_not_found']]
    order_id: Required[str]

class WireWorkOrderRefusalOperationNotServed(TypedDict, total=False):
    code: Required[Literal['operation_not_served']]
    operation: Required[Literal['offer_transfer', 'offer_assign', 'accept', 'decline', 'withdraw', 'close', 'sever']]

class WireWorkOrderRefusalAuthorityNotKnown(TypedDict, total=False):
    code: Required[Literal['authority_not_known']]

WireWorkOrderRefusal = WireWorkOrderRefusalActorRequired | WireWorkOrderRefusalNotIntendedAcceptor | WireWorkOrderRefusalNotOfferer | WireWorkOrderRefusalNotHolder | WireWorkOrderRefusalStaleOrderVersion | WireWorkOrderRefusalOrderStateMismatch | WireWorkOrderRefusalOfferExpired | WireWorkOrderRefusalItemRevisionMoved | WireWorkOrderRefusalOldOwnerMismatch | WireWorkOrderRefusalOldOwnerLeaseExpired | WireWorkOrderRefusalItemNotTransferable | WireWorkOrderRefusalAcceptorNotSeated | WireWorkOrderRefusalParentNotHeld | WireWorkOrderRefusalOrderPending | WireWorkOrderRefusalOrderHeld | WireWorkOrderRefusalOrderCloseRequired | WireWorkOrderRefusalEvidenceRequired | WireWorkOrderRefusalEvidenceUnknown | WireWorkOrderRefusalAttentionTargetOccupied | WireWorkOrderRefusalAuthorityNotLive | WireWorkOrderRefusalAuthorityFenceUnsupported | WireWorkOrderRefusalProtocolUnsupported | WireWorkOrderRefusalCustodyStaysLocal | WireWorkOrderRefusalCounterpartDecides | WireWorkOrderRefusalOrderNotFound | WireWorkOrderRefusalOperationNotServed | WireWorkOrderRefusalAuthorityNotKnown

# Whether the other side of an exchange has an offer this graph sent it,
# as the host answers at the time of a read
# ([`WorkOrderHostFacts::sending_half_carried`](crate::WorkOrderHostFacts::sending_half_carried)).
#
# An offer to the other side of an exchange is committed in the offerer's
# graph first, and the host then writes its receiving half in the other
# graph. Between the two the order is `offered` here while nobody on the
# other side can decide it yet. The offerer is told so on its read of the
# order ([`WorkOrderRead::carried`](crate::WorkOrderRead::carried)), as is
# an operator the host marked, on its one read of an order by its id.
# Nobody else is told.
#
# Three answers, and no cause: why a half is not written yet is the
# host's and its operator's, and the answer is the same whatever stands
# on the other side. "Not known" is the absence of an answer, never
# "carried" in its place. It decides nothing: no input stands on it, it is
# held across no commit and it is stored nowhere.
WorkOrderCarried = Literal['carried', 'not_yet', 'not_known']

# How a request names a party: by what the caller knows, with nothing the
# host binds.
#
# A designation selects a target and grants nothing. It has no seat and no
# declaration generation: the commit pins those from host facts when it
# makes the [`WorkOrderParty`] of the record, so neither appears in any
# request shape and a caller cannot supply one.
class WorkOrderDesignationLocal(TypedDict, total=False):
    key: Required[WorkOwnerKey]
    kind: Required[Literal['local']]

class WorkOrderDesignationCounterpart(TypedDict, total=False):
    exchange: Required[WorkExchangeId]
    kind: Required[Literal['counterpart']]
    party_ref: Required[WorkCounterpartPartyRef]

WorkOrderDesignation = WorkOrderDesignationLocal | WorkOrderDesignationCounterpart

# What happened, on the order ledger.
#
# On the wire this vocabulary is declared tolerant from its first release:
# an SDK reader shows the kinds it knows and skips the rest, so a later
# kind is not a break for a client. THIS type is closed on purpose: a
# ledger entry whose kind this build does not know was written by a later
# build, and reading the ledger must fail on it, never drop it, because a
# projection rebuilt from a ledger with an entry left out would be wrong
# without saying so.
WorkOrderEventKind = Literal['offered', 'accepted', 'declined', 'withdrawn', 'superseded', 'expired', 'closed', 'lapsed', 'severed', 'take_back_requested']

# What an order is about.
WorkOrderKind = Literal['transfer', 'assign']

# One side of an order, as a record holds it.
#
# A local mob member is pinned to the seat the commit bound it in; a
# counterpart is pinned to the generation of the host declaration it was
# admitted under. A request never carries a party: it carries a
# [`WorkOrderDesignation`].
#
# A stored party is decoded through the same checks its constructors make,
# so a record cannot hold what no constructor builds: a mob member with no
# seat, or a seat on another kind of owner. The decode passes over a key it
# does not know at the party's own level, so a record a later release wrote
# still reads here; a designation, which comes from a request, refuses one.
class WorkOrderPartyLocal(TypedDict, total=False):
    key: Required[WorkOwnerKey]
    kind: Required[Literal['local']]
    seat: NotRequired[Optional[WorkMemberSeat]]

class WorkOrderPartyCounterpart(TypedDict, total=False):
    exchange: Required[WorkExchangeId]
    generation: Required[int]
    kind: Required[Literal['counterpart']]
    party_ref: Required[WorkCounterpartPartyRef]

WorkOrderParty = WorkOrderPartyLocal | WorkOrderPartyCounterpart

# The part the bound actor plays in an order, for a read of its own
# orders.
WorkOrderRole = Literal['acceptor', 'offerer', 'holder']

# How a read classifies an order against the present, without writing.
#
# A commit that ends a holder's claim also ends its order. A write made by
# an older release, which knows no orders, does not; until an input
# observes what such a write did, a read reports it here, so an order is
# never listed as pending or held when it no longer is.
WorkOrderStanding = Literal['current', 'offer_expired_unobserved', 'holder_lapsed_unobserved', 'item_ended_unobserved', 'not_classified']

# Lifecycle state of an order.
#
# The transitions are owned by the order's lifecycle machine; this is the
# projected vocabulary.
WorkOrderState = Literal['offered', 'accepted', 'declined', 'withdrawn', 'superseded', 'expired', 'closed', 'lapsed', 'severed']

# WorkGraph RPC helper wire type for WorkOwnerKind.
WorkOwnerKind = Literal['principal', 'agent', 'session', 'mob', 'label']

# WorkGraph RPC helper wire type for WorkStatus.
WorkStatus = Literal['open', 'in_progress', 'blocked', 'completed', 'cancelled', 'failed']

# A refusal of the responsibility register as a caller may see it: `code`
# is the stable error code string, and the one refusal that names
# versions carries them beside it.
#
# The code set is closed: an SDK rejects a code it does not know and never
# reads it as another. `workgraph/register/read` answers three of them:
# `actor_required`, `responsibility_not_found` and `authority_not_known`
# (the host could not read its roster; it says nothing about any
# responsibility).
class WireWorkRegisterRefusalActorRequired(TypedDict, total=False):
    code: Required[Literal['actor_required']]

class WireWorkRegisterRefusalResponsibilityNotFound(TypedDict, total=False):
    code: Required[Literal['responsibility_not_found']]

class WireWorkRegisterRefusalResponsibilityExists(TypedDict, total=False):
    code: Required[Literal['responsibility_exists']]

class WireWorkRegisterRefusalWorkNotHeld(TypedDict, total=False):
    code: Required[Literal['work_not_held']]

class WireWorkRegisterRefusalNotAChild(TypedDict, total=False):
    code: Required[Literal['not_a_child']]

class WireWorkRegisterRefusalNotResponsible(TypedDict, total=False):
    code: Required[Literal['not_responsible']]

class WireWorkRegisterRefusalParticipantNotSeated(TypedDict, total=False):
    code: Required[Literal['participant_not_seated']]

class WireWorkRegisterRefusalParticipantExists(TypedDict, total=False):
    code: Required[Literal['participant_exists']]

class WireWorkRegisterRefusalProposalNotFound(TypedDict, total=False):
    code: Required[Literal['proposal_not_found']]

class WireWorkRegisterRefusalProposalNotOpen(TypedDict, total=False):
    code: Required[Literal['proposal_not_open']]

class WireWorkRegisterRefusalNotTheDecider(TypedDict, total=False):
    code: Required[Literal['not_the_decider']]

class WireWorkRegisterRefusalOutsideDeciderScope(TypedDict, total=False):
    code: Required[Literal['outside_decider_scope']]

class WireWorkRegisterRefusalWorkNotUnderResponsibility(TypedDict, total=False):
    code: Required[Literal['work_not_under_responsibility']]

class WireWorkRegisterRefusalRulingNotOperative(TypedDict, total=False):
    code: Required[Literal['ruling_not_operative']]

class WireWorkRegisterRefusalStaleRegisterVersion(TypedDict, total=False):
    code: Required[Literal['stale_register_version']]
    current: Required[int]
    expected: Required[int]

class WireWorkRegisterRefusalNotTheSuccessor(TypedDict, total=False):
    code: Required[Literal['not_the_successor']]

class WireWorkRegisterRefusalAuthorityNotLive(TypedDict, total=False):
    code: Required[Literal['authority_not_live']]

class WireWorkRegisterRefusalAuthorityNotKnown(TypedDict, total=False):
    code: Required[Literal['authority_not_known']]

class WireWorkRegisterRefusalReplacementTooNarrow(TypedDict, total=False):
    code: Required[Literal['replacement_too_narrow']]

WireWorkRegisterRefusal = WireWorkRegisterRefusalActorRequired | WireWorkRegisterRefusalResponsibilityNotFound | WireWorkRegisterRefusalResponsibilityExists | WireWorkRegisterRefusalWorkNotHeld | WireWorkRegisterRefusalNotAChild | WireWorkRegisterRefusalNotResponsible | WireWorkRegisterRefusalParticipantNotSeated | WireWorkRegisterRefusalParticipantExists | WireWorkRegisterRefusalProposalNotFound | WireWorkRegisterRefusalProposalNotOpen | WireWorkRegisterRefusalNotTheDecider | WireWorkRegisterRefusalOutsideDeciderScope | WireWorkRegisterRefusalWorkNotUnderResponsibility | WireWorkRegisterRefusalRulingNotOperative | WireWorkRegisterRefusalStaleRegisterVersion | WireWorkRegisterRefusalNotTheSuccessor | WireWorkRegisterRefusalAuthorityNotLive | WireWorkRegisterRefusalAuthorityNotKnown | WireWorkRegisterRefusalReplacementTooNarrow

# How the host established who an actor is.
WorkActorSource = Literal['mob_member', 'host_principal', 'counterpart']

# Where a decision grant comes from, as the host states it.
class WorkGrantSourceHostDeclaration(TypedDict, total=False):
    kind: Required[Literal['host_declaration']]
    reference: Required[str]

class WorkGrantSourcePrincipal(TypedDict, total=False):
    key: Required[WorkOwnerKey]
    kind: Required[Literal['principal']]

class WorkGrantSourceHostDeclarationWithTerms(TypedDict, total=False):
    kind: Required[Literal['host_declaration_with_terms']]
    reference: Required[str]
    terms: Required[WorkDecisionTerms]

class WorkGrantSourcePrincipalWithTerms(TypedDict, total=False):
    key: Required[WorkOwnerKey]
    kind: Required[Literal['principal_with_terms']]
    terms: Required[WorkDecisionTerms]

WorkGrantSource = WorkGrantSourceHostDeclaration | WorkGrantSourcePrincipal | WorkGrantSourceHostDeclarationWithTerms | WorkGrantSourcePrincipalWithTerms

# The two roles a responsible party can name a participant in.
WorkParticipantRole = Literal['consulted', 'informed']

# The state of a proposal.
WorkProposalState = Literal['open', 'ruled']

# How a party takes part in a responsibility.
WorkRegisterRole = Literal['responsible', 'decider', 'consulted', 'informed']

# The step a register input takes.
WorkRegisterStep = Literal['open', 'delegate', 'name', 'bind_decider', 'propose', 'answer', 'rule', 'take_over', 'revoke', 'delete', 'spend']

# Caller-owned key that makes one work item admission exact and durable.
#
# Within a realm and namespace the key admits at most one item. Repeating a
# keyed create with the same request returns that item
# ([`WorkAdmissionOutcome::Replayed`]); the same key with a different request
# is a typed [`WorkAdmissionOutcome::Conflict`], never a silent duplicate or an
# overwrite. The key is admission identity only: it grants no authority and is
# not a display or provenance reference (use [`ExternalWorkRef`] for those).
#
# Unlike [`WorkItemId`], the value must already be canonical: surrounding
# whitespace is rejected rather than trimmed, so two distinct caller strings
# can never collapse onto one admission.
WorkAdmissionKey = str

# The state of a responsibility.
WorkResponsibilityState = Literal['held']

# The state of a ruling.
WorkRulingState = Literal['operative', 'superseded', 'revoked', 'spent', 'deleted']

# What a ruling says to its proposal.
WorkVerdict = Literal['approved', 'rejected']

# How the participant understands the force of the quoted words.
WorkDecisionStrength = Literal['preference', 'request', 'requirement', 'prohibition', 'permission', 'uncertain']

# The participant's confidence in this interpretation.
WorkDecisionCertainty = Literal['high', 'medium', 'low']

# How long a decision applies. On an interpretation this is the
# participant's reading only. A host grant must specify once or standing.
WorkDecisionDuration = Literal['once', 'standing', 'unspecified']

# One topic a decision can be about, as the host names it. Core
# compares topics for equality and never reads a meaning from one.
WorkDecisionTopic = str

# What a decision may be about: a set of topics.
#
# A decider is bound with a scope and a proposal states one; the decider
# may rule on a proposal only where its bound scope covers the proposal's,
# which is set inclusion and nothing else.
WorkDecisionScope = list[WorkDecisionTopic]

# The host's own name for a decision grant. Core records it and never
# interprets it.
WorkGrantRef = str

# Identity of one proposal within its realm and namespace. Minted by
# the service when the proposal commits.
WorkProposalId = str

# Identity of one responsibility within its realm and namespace.
# Minted by the service when the responsibility is opened or
# delegated; a caller never chooses it.
WorkResponsibilityId = str

# Identity of one ruling within its realm and namespace. Minted by the
# service when the ruling commits.
WorkRulingId = str

# A lasting host identity within the register's realm and namespace.
WorkDecisionSubjectId = str

# An additional, stable subject within this responsibility's namespace.
# Host IDs identify the enduring subject, never a session or seat token.
class WorkDecisionSubjectAgent(TypedDict, total=False):
    id: Required[WorkDecisionSubjectId]
    kind: Required[Literal['agent']]

class WorkDecisionSubjectProfile(TypedDict, total=False):
    id: Required[WorkDecisionSubjectId]
    kind: Required[Literal['profile']]

class WorkDecisionSubjectMob(TypedDict, total=False):
    id: Required[WorkDecisionSubjectId]
    kind: Required[Literal['mob']]

class WorkDecisionSubjectHousehold(TypedDict, total=False):
    id: Required[WorkDecisionSubjectId]
    kind: Required[Literal['household']]

class WorkDecisionSubjectTopic(TypedDict, total=False):
    id: Required[WorkDecisionTopic]
    kind: Required[Literal['topic']]

WorkDecisionSubject = WorkDecisionSubjectAgent | WorkDecisionSubjectProfile | WorkDecisionSubjectMob | WorkDecisionSubjectHousehold | WorkDecisionSubjectTopic

# How the host establishes the decision maker's authority. A grant
# issuer and a quoted speaker can both differ from the decision maker.
class WorkDecisionAuthorityPerson(TypedDict, total=False):
    identity: Required[WorkDecisionIdentity]
    kind: Required[Literal['person']]

class WorkDecisionAuthorityHostDeclaration(TypedDict, total=False):
    kind: Required[Literal['host_declaration']]

class WorkDecisionAuthorityDelegatedAgent(TypedDict, total=False):
    grant_ends_at: Required[str]
    kind: Required[Literal['delegated_agent']]

class WorkDecisionAuthorityAgentConvention(TypedDict, total=False):
    kind: Required[Literal['agent_convention']]

class WorkDecisionAuthorityNonDecidingSource(TypedDict, total=False):
    kind: Required[Literal['non_deciding_source']]

WorkDecisionAuthority = WorkDecisionAuthorityPerson | WorkDecisionAuthorityHostDeclaration | WorkDecisionAuthorityDelegatedAgent | WorkDecisionAuthorityAgentConvention | WorkDecisionAuthorityNonDecidingSource

# One input to the register.
#
# Every input but `open` names the responsibility or its work and the version
# it was made on. A request names parties by designation; the commit pins
# them from the host's answers.
class WorkRegisterInputOpen(TypedDict, total=False):
    step: Required[Literal['open']]
    work_id: Required[str]

class WorkRegisterInputDelegate(TypedDict, total=False):
    child_work_id: Required[str]
    expected_version: Required[int]
    responsibility_id: Required[WorkResponsibilityId]
    step: Required[Literal['delegate']]
    to: Required[WorkOrderDesignation]

class WorkRegisterInputName(TypedDict, total=False):
    expected_version: Required[int]
    participant: Required[WorkOrderDesignation]
    responsibility_id: Required[WorkResponsibilityId]
    role: Required[WorkParticipantRole]
    step: Required[Literal['name']]

class WorkRegisterInputBindDecider(TypedDict, total=False):
    decider: Required[WorkOrderDesignation]
    expected_version: Required[int]
    responsibility_id: Required[WorkResponsibilityId]
    scope: Required[WorkDecisionScope]
    step: Required[Literal['bind_decider']]

class WorkRegisterInputPropose(TypedDict, total=False):
    affects: NotRequired[list[str]]
    expected_version: Required[int]
    question: Required[str]
    responsibility_id: Required[WorkResponsibilityId]
    scope: Required[WorkDecisionScope]
    step: Required[Literal['propose']]

class WorkRegisterInputAnswer(TypedDict, total=False):
    expected_version: Required[int]
    interpretation: NotRequired[Optional[WorkDecisionInterpretation]]
    proposal_id: Required[WorkProposalId]
    responsibility_id: Required[WorkResponsibilityId]
    step: Required[Literal['answer']]
    text: Required[str]

class WorkRegisterInputRule(TypedDict, total=False):
    exceptions: NotRequired[list[WorkRulingException]]
    expected_version: Required[int]
    proposal_id: Required[WorkProposalId]
    reason: NotRequired[Optional[str]]
    responsibility_id: Required[WorkResponsibilityId]
    statement: Required[str]
    step: Required[Literal['rule']]
    supersedes: NotRequired[Optional[WorkRulingId]]
    verdict: Required[WorkVerdict]

class WorkRegisterInputTakeOver(TypedDict, total=False):
    expected_version: Required[int]
    step: Required[Literal['take_over']]
    work_id: Required[str]

class WorkRegisterInputRevoke(TypedDict, total=False):
    expected_version: Required[int]
    reason: Required[str]
    responsibility_id: Required[WorkResponsibilityId]
    ruling_id: Required[WorkRulingId]
    step: Required[Literal['revoke']]

class WorkRegisterInputDelete(TypedDict, total=False):
    expected_version: Required[int]
    reason: Required[str]
    responsibility_id: Required[WorkResponsibilityId]
    ruling_id: Required[WorkRulingId]
    step: Required[Literal['delete']]

class WorkRegisterInputSpend(TypedDict, total=False):
    action_id: Required[str]
    expected_version: Required[int]
    responsibility_id: Required[WorkResponsibilityId]
    ruling_id: Required[WorkRulingId]
    step: Required[Literal['spend']]

WorkRegisterInput = WorkRegisterInputOpen | WorkRegisterInputDelegate | WorkRegisterInputName | WorkRegisterInputBindDecider | WorkRegisterInputPropose | WorkRegisterInputAnswer | WorkRegisterInputRule | WorkRegisterInputTakeOver | WorkRegisterInputRevoke | WorkRegisterInputDelete | WorkRegisterInputSpend

# Result of a keyed register input that was not refused.
class WorkRegisterOutcomeCommitted(TypedDict, total=False):
    outcome: Required[Literal['committed']]
    receipt: Required[WorkRegisterReceipt]

class WorkRegisterOutcomeReplayed(TypedDict, total=False):
    outcome: Required[Literal['replayed']]
    receipt: Required[WorkRegisterReceipt]

class WorkRegisterOutcomeConflict(TypedDict, total=False):
    input_key: Required[WorkAdmissionKey]
    outcome: Required[Literal['conflict']]
    step: Required[WorkRegisterStep]

WorkRegisterOutcome = WorkRegisterOutcomeCommitted | WorkRegisterOutcomeReplayed | WorkRegisterOutcomeConflict

# What a wait is waiting for.
# A status word: the values listed are the ones this version knows, and a
# reader keeps any other word as it is.
WorkWaitCondition = Literal['closed', 'evidence'] | str

# What ended a wait, as the status read says it: the cause of the wake the
# ending owes the waiter.
# A status word: the values listed are the ones this version knows, and a
# reader keeps any other word as it is.
WorkWaitEndedBy = Literal['condition_met', 'item_closed_first', 'deadline_passed'] | str

# What a wait's condition is judged over.
# A status word: the values listed are the ones this version knows, and a
# reader keeps any other word as it is.
WorkWaitOn = Literal['item', 'checklist'] | str

# How a wait stands, as one word.
# A status word: the values listed are the ones this version knows, and a
# reader keeps any other word as it is.
WorkWaitState = Literal['waiting', 'satisfied', 'timed_out', 'item_closed'] | str

# How one of a wait's two possible wakes stands.
# A status word: the values listed are the ones this version knows, and a
# reader keeps any other word as it is.
WorkWaitWakeState = Literal['not_owed', 'owed', 'delivered', 'undeliverable', 'owner_not_found'] | str

WorkGraphStatus = Literal["open", "in_progress", "blocked", "completed", "cancelled", "failed"]

WorkGraphPriority = Literal["low", "medium", "high"]

WorkOrderRefusalCode = Literal["actor_required", "not_intended_acceptor", "not_offerer", "not_holder", "stale_order_version", "order_state_mismatch", "offer_expired", "item_revision_moved", "old_owner_mismatch", "old_owner_lease_expired", "item_not_transferable", "acceptor_not_seated", "parent_not_held", "order_pending", "order_held", "order_close_required", "evidence_required", "evidence_unknown", "attention_target_occupied", "authority_not_live", "authority_fence_unsupported", "protocol_unsupported", "custody_stays_local", "counterpart_decides", "order_not_found", "operation_not_served", "authority_not_known"]

WorkRegisterRefusalCode = Literal["actor_required", "responsibility_not_found", "responsibility_exists", "work_not_held", "not_a_child", "not_responsible", "participant_not_seated", "participant_exists", "proposal_not_found", "proposal_not_open", "not_the_decider", "outside_decider_scope", "work_not_under_responsibility", "ruling_not_operative", "stale_register_version", "not_the_successor", "authority_not_live", "authority_not_known", "replacement_too_narrow"]

# Shared operation kind for live MCP operations.
McpLiveOperation = Literal['add', 'remove', 'reload']

# Shared status for live MCP operations.
McpLiveOpStatus = Literal['staged', 'applied', 'rejected']

# HTTP transport selection for URL-based servers
McpHttpTransport = Literal['streamable-http', 'sse']

# Target for a mob wire/unwire call.
MobPeerTarget = dict[str, str] | dict[str, WireTrustedPeerSpec]

# Public render class contract for mob member delivery.
WireRenderClass = Literal['user_prompt', 'peer_message', 'peer_request', 'peer_response', 'external_event', 'flow_step', 'continuation', 'system_notice', 'tool_scope_notice', 'ops_progress']

# Public render salience contract for mob member delivery.
WireRenderSalience = Literal['background', 'normal', 'important', 'urgent']

# Public runtime state projection used by RPC surfaces.
WireRuntimeState = Literal['initializing', 'idle', 'attached', 'running', 'retired', 'stopped', 'destroyed']

# Turning mode for a provider realtime session.
RealtimeTurningMode = Literal['provider_managed', 'explicit_commit']

# Input modality kind.
RealtimeInputKind = Literal['text', 'audio', 'video'] | Literal['image']

# Output modality kind.
RealtimeOutputKind = Literal['text', 'audio', 'video']

# Modality-neutral provider input chunk.
class RealtimeInputChunkTextChunk(TypedDict, total=False):
    text: Required[str]
    kind: Required[Literal['text_chunk']]

class RealtimeInputChunkAudioChunk(TypedDict, total=False):
    channels: Required[int]
    data: Required[str]
    mime_type: Required[str]
    sample_rate_hz: Required[int]
    kind: Required[Literal['audio_chunk']]

class RealtimeInputChunkVideoChunk(TypedDict, total=False):
    data: Required[str]
    mime_type: Required[str]
    kind: Required[Literal['video_chunk']]

class RealtimeInputChunkImageChunk(TypedDict, total=False):
    data: Required[str]
    idempotency_key: Required[str]
    mime_type: Required[str]
    kind: Required[Literal['image_chunk']]

RealtimeInputChunk = RealtimeInputChunkTextChunk | RealtimeInputChunkAudioChunk | RealtimeInputChunkVideoChunk | RealtimeInputChunkImageChunk

# Modality-tagged input chunk for `live/send_input`.
#
# Audio / image / video-frame payloads are base64 strings (`data`); the
# modality-specific metadata (`sample_rate_hz` / `channels` for audio,
# `mime` for image, `codec` / `timestamp_ms` for video frames) lets the
# adapter validate against the negotiated provider format.
#
# T11: `Image` and `VideoFrame` mirror the typed variants on
# [`meerkat_core::live_adapter::LiveInputChunk`]. Adapters that do not
# implement a variant must reject with a typed
# `LiveAdapterErrorCode::ConfigRejected` rather than collapsing onto a
# free-form provider error string.
class LiveInputChunkWireAudio(TypedDict, total=False):
    channels: Required[int]
    data: Required[str]
    kind: Required[Literal['audio']]
    sample_rate_hz: Required[int]

class LiveInputChunkWireText(TypedDict, total=False):
    kind: Required[Literal['text']]
    text: Required[str]

class LiveInputChunkWireImage(TypedDict, total=False):
    data: Required[str]
    idempotency_key: Required[str]
    kind: Required[Literal['image']]
    mime: Required[str]

class LiveInputChunkWireVideoFrame(TypedDict, total=False):
    codec: Required[str]
    data: Required[str]
    kind: Required[Literal['video_frame']]
    timestamp_ms: Required[int]

LiveInputChunkWire = LiveInputChunkWireAudio | LiveInputChunkWireText | LiveInputChunkWireImage | LiveInputChunkWireVideoFrame

# Discriminator for runtime-backed input submission responses.
RuntimeAcceptOutcomeType = Literal['accepted', 'deduplicated', 'rejected']

# Public input lifecycle state projection used by RPC surfaces.
WireInputLifecycleState = Literal['accepted', 'queued', 'staged', 'applied', 'applied_pending_consumption', 'consumed', 'superseded', 'coalesced', 'abandoned']

# Canonical stop reason for transcript messages.
WireStopReason = Literal['end_turn', 'tool_use', 'max_tokens', 'stop_sequence', 'content_filter', 'cancelled', 'refusal', 'pause_turn', 'context_window_exceeded']

# Wire-safe tool result content that handles both legacy string and array formats.
WireToolResultContent = str | list[WireContentBlock]

# Wire-safe projection of [`meerkat_core::Provider`].
#
# `WireProvider` pins each provider's canonical wire name with an explicit
# `#[serde(rename)]` (`"openai"`, `"anthropic"`, `"gemini"`, …). The core
# `Provider` enum now agrees (its `OpenAI` variant carries an explicit
# `#[serde(rename = "openai")]` so `rename_all = "snake_case"` can no longer
# mangle it into `"open_a_i"`); `WireProvider` exists as the dedicated wire
# mirror so SDK consumers get a stable, explicitly-named contract plus the
# fail-loud `Unknown` sentinel below, per the wire-mirror dogma used
# throughout this module.
WireProvider = Literal['anthropic', 'openai', 'gemini', 'self_hosted', 'other'] | Literal['unknown']

# Provider continuity metadata for transcript blocks.
class WireProviderMetaAnthropic(TypedDict, total=False):
    provider: Required[Literal['anthropic']]
    signature: Required[str]

class WireProviderMetaAnthropicRedacted(TypedDict, total=False):
    data: Required[str]
    provider: Required[Literal['anthropic_redacted']]

class WireProviderMetaAnthropicCompaction(TypedDict, total=False):
    content: Required[str]
    provider: Required[Literal['anthropic_compaction']]

class WireProviderMetaGemini(TypedDict, total=False):
    provider: Required[Literal['gemini']]
    thoughtSignature: Required[str]

class WireProviderMetaGeminiFunctionCall(TypedDict, total=False):
    provider: Required[Literal['gemini_function_call']]
    provider_id: Required[str]
    thoughtSignature: NotRequired[Optional[str]]

class WireProviderMetaOpenAi(TypedDict, total=False):
    encrypted_content: NotRequired[Optional[str]]
    id: Required[str]
    phase: NotRequired[Optional[str]]
    provider: Required[Literal['open_ai']]
    response_id: NotRequired[Optional[str]]

class WireProviderMetaOpenAiResponse(TypedDict, total=False):
    provider: Required[Literal['open_ai_response']]
    response_id: Required[str]

class WireProviderMetaOpenAiAssistantMessage(TypedDict, total=False):
    id: Required[str]
    phase: NotRequired[Optional[OpenAiAssistantPhase]]
    provider: Required[Literal['open_ai_assistant_message']]
    response_id: NotRequired[Optional[str]]

class WireProviderMetaUnknown(TypedDict, total=False):
    provider: Required[Literal['unknown']]

WireProviderMeta = WireProviderMetaAnthropic | WireProviderMetaAnthropicRedacted | WireProviderMetaAnthropicCompaction | WireProviderMetaGemini | WireProviderMetaGeminiFunctionCall | WireProviderMetaOpenAi | WireProviderMetaOpenAiResponse | WireProviderMetaOpenAiAssistantMessage | WireProviderMetaUnknown

# Wire projection of `meerkat_core::TranscriptSource`. Lane provenance
# for spoken-transcript blocks.
#
# R7-4 (P3 dogma): the previous shape used a wildcard arm in
# `From<TranscriptSource>` that fell through to `Spoken`, silently
# misattributing future core variants as user-spoken transcript. The
# fix mirrors the live-wire pattern from R5-3 / R6-5 — future core
# variants surface as `Unknown { debug }` (a fail-loud sentinel), and
# the reverse direction is `TryFrom` returning
# `WireConversionError::TranscriptSource { debug }` for the `Unknown`
# case rather than fabricating a typed `Spoken`.
class WireTranscriptSourceSpoken(TypedDict, total=False):
    kind: Required[Literal['spoken']]

class WireTranscriptSourceSpokenUnmeasured(TypedDict, total=False):
    kind: Required[Literal['spoken_unmeasured']]

class WireTranscriptSourceUnknown(TypedDict, total=False):
    debug: Required[str]
    kind: Required[Literal['unknown']]

WireTranscriptSource = WireTranscriptSourceSpoken | WireTranscriptSourceSpokenUnmeasured | WireTranscriptSourceUnknown

# Transcript block inside a block-assistant message.
#
# Not `PartialEq`: `ToolUse.args` is `Box<RawValue>` for pass-through
# fidelity (core invariant — opaque from provider to dispatcher), and
# `RawValue` does not derive equality. Equivalence checks should
# round-trip through serialization and compare the serialized bytes.
class WireAssistantBlockTextData(TypedDict, total=False):
    meta: NotRequired[Optional[WireProviderMeta]]
    text: Required[str]

class WireAssistantBlockText(TypedDict, total=False):
    block_type: Required[Literal['text']]
    data: Required[WireAssistantBlockTextData]

class WireAssistantBlockTranscriptData(TypedDict, total=False):
    meta: NotRequired[Optional[WireProviderMeta]]
    source: Required[WireTranscriptSource]
    text: Required[str]

class WireAssistantBlockTranscript(TypedDict, total=False):
    block_type: Required[Literal['transcript']]
    data: Required[WireAssistantBlockTranscriptData]

class WireAssistantBlockReasoningData(TypedDict, total=False):
    meta: NotRequired[Optional[WireProviderMeta]]
    text: NotRequired[str]

class WireAssistantBlockReasoning(TypedDict, total=False):
    block_type: Required[Literal['reasoning']]
    data: Required[WireAssistantBlockReasoningData]

class WireAssistantBlockToolUseData(TypedDict, total=False):
    args: Required[Any]
    id: Required[str]
    meta: NotRequired[Optional[WireProviderMeta]]
    name: Required[str]

class WireAssistantBlockToolUse(TypedDict, total=False):
    block_type: Required[Literal['tool_use']]
    data: Required[WireAssistantBlockToolUseData]

class WireAssistantBlockServerToolContentData(TypedDict, total=False):
    content: Required[Any]
    id: NotRequired[Optional[str]]
    kind: Required[WireServerToolKind]
    meta: NotRequired[Optional[WireProviderMeta]]

class WireAssistantBlockServerToolContent(TypedDict, total=False):
    block_type: Required[Literal['server_tool_content']]
    data: Required[WireAssistantBlockServerToolContentData]

class WireAssistantBlockImageData(TypedDict, total=False):
    blob_ref: Required[BlobRef]
    height: Required[int]
    image_id: Required[AssistantImageId]
    media_type: Required[str]
    meta: Required[ProviderImageMetadata]
    revised_prompt: Required[RevisedPromptDisposition]
    width: Required[int]

class WireAssistantBlockImage(TypedDict, total=False):
    block_type: Required[Literal['image']]
    data: Required[WireAssistantBlockImageData]

class WireAssistantBlockUnknown(TypedDict, total=False):
    block_type: Required[Literal['unknown']]

WireAssistantBlock = WireAssistantBlockText | WireAssistantBlockTranscript | WireAssistantBlockReasoning | WireAssistantBlockToolUse | WireAssistantBlockServerToolContent | WireAssistantBlockImage | WireAssistantBlockUnknown

@dataclass
class TranscriptRewriteReason:
    """Audit annotation carried with a transcript rewrite commit.

The free-form kind is for review, debugging, and provenance only. It never
classifies a rewrite as compaction; [`TranscriptRewriteSelection`] owns that
semantic through its opaque typed compaction range."""
    kind: str
    note: Optional[str] = None


@dataclass
class CompactionRewriteRange:
    """Opaque range carried by the typed compaction rewrite semantic."""
    end: int
    start: int


@dataclass
class TranscriptEditRewriteRange:
    """Opaque current-format range carried by an ordinary transcript edit."""
    end: int
    start: int


# A concrete transcript span selected for same-session rewrite.
class TranscriptRewriteSelectionMessageRange(TypedDict, total=False):
    end: Required[int]
    start: Required[int]
    type: Required[Literal['message_range']]

class TranscriptRewriteSelectionEditMessageRange(TypedDict, total=False):
    range: Required[TranscriptEditRewriteRange]
    type: Required[Literal['edit_message_range']]

class TranscriptRewriteSelectionCompactionMessageRange(TypedDict, total=False):
    range: Required[CompactionRewriteRange]
    type: Required[Literal['compaction_message_range']]

TranscriptRewriteSelection = TranscriptRewriteSelectionMessageRange | TranscriptRewriteSelectionEditMessageRange | TranscriptRewriteSelectionCompactionMessageRange

# Session-scoped identity of one committed assistant message occurrence.
#
# The agent loop mints this id when a provider turn starts, before any
# streamed delta, and stamps the same value on every live event for that
# message (`turn_started`, `text_delta`, `text_complete`, `reasoning_*`,
# `server_tool_content`, `assistant_image_appended`, `turn_completed`) and on
# the canonical [`BlockAssistantMessage`] it commits. A consumer joins live
# rows to history by this id alone; it never has to compare text or rank.
#
# The value is opaque. It is never derived from content, so two
# byte-identical answers always carry different ids, and it is not a
# timestamp: native builds happen to mint UUIDv7 while browser builds mint
# UUIDv4, so ordering by the id is meaningless. Only `meerkat-core` mints
# ids; other crates copy and compare them. Persisted and wire values
# round-trip verbatim through serde.
#
# Retries of the same provider turn (same-model, empty-output, stall,
# timeout, model fallback, and a re-poll after compaction) reuse the id, so
# an id is on at most one committed message. Rows a live display-text drain
# commits get their own id when committed. Messages written before this
# field existed, rows the realtime transcript materializer commits (they
# pair with the live transport's realtime observations through
# [`RealtimeMessageOrigin::provider_item_ids`]), and compaction summaries
# carry none.
AssistantMessageId = str

# Fork transcript replacement helper type for BackgroundJobTerminalStatus.
BackgroundJobTerminalStatus = Literal['completed', 'failed', 'aborted', 'cancelled', 'retired', 'terminated']

# Fork transcript replacement helper type for CommsNoticeKind.
CommsNoticeKind = str

# Canonical realm-local blob identifier.
#
# The identifier is content-addressed, but storage and GC semantics remain
# realm-scoped.
BlobId = str

# Fork transcript replacement helper type for ContentBlock.
class ContentBlockText(TypedDict, total=False):
    text: Required[str]
    type: Required[Literal['text']]

class ContentBlockImageInline(TypedDict, total=False):
    media_type: Required[str]
    type: Required[Literal['image']]
    data: Required[str]
    source: Required[Literal['inline']]

class ContentBlockImageBlob(TypedDict, total=False):
    media_type: Required[str]
    type: Required[Literal['image']]
    blob_id: Required[BlobId]
    source: Required[Literal['blob']]

class ContentBlockVideoInline(TypedDict, total=False):
    duration_ms: Required[int]
    media_type: Required[str]
    type: Required[Literal['video']]
    data: Required[str]
    source: Required[Literal['inline']]

class ContentBlockVideoUri(TypedDict, total=False):
    duration_ms: Required[int]
    media_type: Required[str]
    type: Required[Literal['video']]
    source: Required[Literal['uri']]
    uri: Required[str]

class ContentBlockStructured(TypedDict, total=False):
    data: Required[Any]
    type: Required[Literal['structured']]

class ContentBlockSkillContext(TypedDict, total=False):
    skill_key: Required[SkillKey]
    text: Required[str]
    type: Required[Literal['skill_context']]

ContentBlock = ContentBlockText | ContentBlockImageInline | ContentBlockImageBlob | ContentBlockVideoInline | ContentBlockVideoUri | ContentBlockStructured | ContentBlockSkillContext

# Which kind of fork a fork notice describes.
ForkNoticeKind = Literal['transcript', 'prompt_context']

@dataclass
class MobMemberBinding:
    """Durable, typed identity of a mob member, carried on
[`SessionMetadata`](crate::session::SessionMetadata).

This is the canonical owner of the `(mob_id, role, member)` identity fact
that ownership routing (`owns_persisted_bridge_session`) and outbound
peer-added payloads previously recovered by splitting the untyped
`comms_name` string and re-deriving the realm by format convention.

`comms_name`/`realm_id`/`peer_meta` remain on the metadata as the transport
routing name and discovery metadata - identity and transport are separate
facts. Old persisted rows written before this field existed deserialize as
`None` (the field is `#[serde(default, skip_serializing_if)]` on the
metadata), so back-read is safe."""
    member: str
    mob_id: str
    role: str


@dataclass
class ForkNoticeSource:
    """The source a fork notice names: the source member when a mob forked one
of its members, and the source session when the forking side knows it."""
    member: Optional[MobMemberBinding] = None
    session_id: Optional[str] = None


# What a fork did with its source's own system prompt and host system
# context.
ForkNoticeSystemPrompt = Literal['not_carried', 'not_applicable']

# Why a fork notice does not compare the source's tools with the child's.
ForkToolsNotComparedReason = Literal['source_not_live', 'placed_source', 'member_host_unsupported', 'seed_unreadable']

# The tools a fork notice names: the source's visible tool names at the fork
# boundary against the child's at its first model call, by name only.
class ForkNoticeToolsCompared(TypedDict, total=False):
    added: NotRequired[list[ToolName]]
    comparison: Required[Literal['compared']]
    omitted: NotRequired[int]
    removed: NotRequired[list[ToolName]]

class ForkNoticeToolsNotCompared(TypedDict, total=False):
    comparison: Required[Literal['not_compared']]
    reason: Required[ForkToolsNotComparedReason]

ForkNoticeTools = ForkNoticeToolsCompared | ForkNoticeToolsNotCompared

@dataclass
class InstructionKeyRef:
    """One instruction key a fork notice names."""
    key: str
    namespace: str


@dataclass
class ForkBoundaryNotice:
    """What a fork child was given of its source, by name only: the typed
content of a [`SystemNoticeBlock::ForkBoundary`](crate::types::SystemNoticeBlock)
notice. `summary` is the notice as the model reads it; a reader that does
not know the block type decodes it as an unknown notice with that summary."""
    child_session_id: str
    fork: ForkNoticeKind
    source: ForkNoticeSource
    source_system_prompt: ForkNoticeSystemPrompt
    summary: str
    tools: ForkNoticeTools
    earlier_rows_omitted: Optional[int] = None
    injected_rows_carried: Optional[int] = None
    injected_rows_removed: Optional[int] = None
    instructions_added: Optional[list[InstructionKeyRef]] = None
    instructions_carried: Optional[list[InstructionKeyRef]] = None
    instructions_removed: Optional[list[InstructionKeyRef]] = None
    skills_carried: Optional[list[SkillKey]] = None
    skills_removed: Optional[list[SkillKey]] = None


# Unique identifier for an interaction.
InteractionId = str

# What kind of input an interrupted run had in flight.
InterruptedInputKind = Literal['prompt', 'peer', 'flow_step', 'external_event', 'continuation', 'operation', 'unknown']

# What settling interrupted-run evidence did to the run the process belonged
# to, as told to the model.
class InterruptedToolRunDispositionInputsSettled(TypedDict, total=False):
    inputs: Required[int]
    kind: Required[Literal['inputs_settled']]
    unrestored: NotRequired[list[InterruptedInputKind]]

class InterruptedToolRunDispositionRunCompleted(TypedDict, total=False):
    kind: Required[Literal['run_completed']]

class InterruptedToolRunDispositionUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

InterruptedToolRunDisposition = InterruptedToolRunDispositionInputsSettled | InterruptedToolRunDispositionRunCompleted | InterruptedToolRunDispositionUnknown

# Sender-declared content-taint classification for peer content.
#
# This is the typed vocabulary for the optional taint declaration a sender
# stamps onto content-bearing comms envelopes (`Message` / `Request` /
# `Response`). `Clean` and `Tainted` are the two DECLARED states.
#
# `None` at the carriers (`MessageKind::*.content_taint`,
# `SystemNoticeBlock::Comms.sender_taint`, runtime `PeerInput.sender_taint`)
# means "the sender made no declaration" — a REAL third state. Receivers
# must never coalesce `None` into `Clean`: an absent declaration carries no
# trust information, while `Clean` is an affirmative sender claim.
SenderContentTaint = Literal['clean', 'tainted']

# Direction for runtime-authored communication metadata.
SystemNoticeDirection = Literal['incoming', 'outgoing', 'internal']

# Canonical runtime identity for a peer.
#
# `PeerId` is the routing key: the router and trust store key by `PeerId`,
# never by `PeerName`. Two peers may legitimately share a display `PeerName`
# (per the Wave-B V5 dogma note), but their `PeerId`s never collide — the
# underlying UUID is globally unique.
#
# Constructed freshly (`PeerId::new`) for a peer minted locally, parsed
# from a hyphenated UUID (`PeerId::parse`) when we've been given an identity
# over the wire, or derived from a 32-byte Ed25519 public key when a transport
# still authenticates by raw signing key.
PeerId = str

# How recovery established that an earlier incarnation's tool process has
# ceased.
class ToolProcessCessationNeverStarted(TypedDict, total=False):
    kind: Required[Literal['never_started']]

class ToolProcessCessationAlreadyExited(TypedDict, total=False):
    kind: Required[Literal['already_exited']]

class ToolProcessCessationGroupReassigned(TypedDict, total=False):
    kind: Required[Literal['group_reassigned']]

class ToolProcessCessationKilledByRecovery(TypedDict, total=False):
    kind: Required[Literal['killed_by_recovery']]
    members: Required[int]

class ToolProcessCessationPriorEnvironmentEnded(TypedDict, total=False):
    kind: Required[Literal['prior_environment_ended']]

class ToolProcessCessationExitedBeforeCommit(TypedDict, total=False):
    kind: Required[Literal['exited_before_commit']]

class ToolProcessCessationForeignIncarnationEnded(TypedDict, total=False):
    kind: Required[Literal['foreign_incarnation_ended']]

class ToolProcessCessationUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

ToolProcessCessation = ToolProcessCessationNeverStarted | ToolProcessCessationAlreadyExited | ToolProcessCessationGroupReassigned | ToolProcessCessationKilledByRecovery | ToolProcessCessationPriorEnvironmentEnded | ToolProcessCessationExitedBeforeCommit | ToolProcessCessationForeignIncarnationEnded | ToolProcessCessationUnknown

# Which kind of owned process a custody entry guards.
class ToolProcessSpawnerShellCall(TypedDict, total=False):
    kind: Required[Literal['shell_call']]

class ToolProcessSpawnerBackgroundJob(TypedDict, total=False):
    job_id: Required[str]
    kind: Required[Literal['background_job']]

class ToolProcessSpawnerMonitor(TypedDict, total=False):
    job_id: Required[str]
    kind: Required[Literal['monitor']]

class ToolProcessSpawnerCommandHook(TypedDict, total=False):
    hook_id: Required[str]
    kind: Required[Literal['command_hook']]

class ToolProcessSpawnerUnknown(TypedDict, total=False):
    kind: Required[Literal['unknown']]

ToolProcessSpawner = ToolProcessSpawnerShellCall | ToolProcessSpawnerBackgroundJob | ToolProcessSpawnerMonitor | ToolProcessSpawnerCommandHook | ToolProcessSpawnerUnknown

# Typed runtime-authored transcript metadata.
#
# These blocks are the durable contract for comms, tool/MCP state, auth,
# background work, and other runtime facts. They are never user-authored text.
class SystemNoticeBlockComms(TypedDict, total=False):
    content: NotRequired[list[ContentBlock]]
    delivery_id: NotRequired[Optional[InteractionId]]
    direction: Required[SystemNoticeDirection]
    in_reply_to: NotRequired[Optional[InteractionId]]
    intent: NotRequired[Optional[str]]
    kind: Required[CommsNoticeKind]
    payload: NotRequired[Any]
    peer: NotRequired[Optional[SystemNoticePeer]]
    request_id: NotRequired[Optional[str]]
    sender_taint: NotRequired[Optional[SenderContentTaint]]
    status: NotRequired[Optional[str]]
    summary: NotRequired[Optional[str]]
    type: Required[Literal['comms']]

class SystemNoticeBlockExternalEvent(TypedDict, total=False):
    body: NotRequired[Optional[str]]
    content: NotRequired[list[ContentBlock]]
    event_type: Required[str]
    payload: NotRequired[Any]
    source: Required[str]
    summary: NotRequired[Optional[str]]
    type: Required[Literal['external_event']]

class SystemNoticeBlockToolConfig(TypedDict, total=False):
    payload: Required[ToolConfigChangedPayload]
    type: Required[Literal['tool_config']]

class SystemNoticeBlockMcp(TypedDict, total=False):
    confinement_refusal: NotRequired[Optional[ConfinementRefusal]]
    detail: NotRequired[Optional[str]]
    operation: NotRequired[Optional[ToolConfigChangeOperation]]
    pending_sources: NotRequired[list[str]]
    persisted: NotRequired[bool]
    phase: NotRequired[Optional[ExternalToolDeltaPhase]]
    server_id: NotRequired[Optional[str]]
    settled: NotRequired[bool]
    type: Required[Literal['mcp']]

class SystemNoticeBlockBackgroundJob(TypedDict, total=False):
    detail: NotRequired[Optional[str]]
    display_name: NotRequired[Optional[str]]
    job_id: Required[str]
    persisted: NotRequired[bool]
    status: Required[BackgroundJobTerminalStatus]
    type: Required[Literal['background_job']]

class SystemNoticeBlockAuth(TypedDict, total=False):
    binding: NotRequired[Optional[str]]
    detail: NotRequired[Optional[str]]
    state: Required[str]
    type: Required[Literal['auth']]

class SystemNoticeBlockRuntimeNotice(TypedDict, total=False):
    category: Required[str]
    content: NotRequired[list[ContentBlock]]
    detail: NotRequired[Optional[str]]
    payload: NotRequired[Any]
    type: Required[Literal['runtime_notice']]

class SystemNoticeBlockToolProcessInterrupted(TypedDict, total=False):
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    cessation: Required[ToolProcessCessation]
    disposition: Required[InterruptedToolRunDisposition]
    run_id: Required[RunId]
    spawner: Required[ToolProcessSpawner]
    tool_call_id: NotRequired[Optional[str]]
    type: Required[Literal['tool_process_interrupted']]

class SystemNoticeBlockForkBoundary(TypedDict, total=False):
    child_session_id: Required[str]
    earlier_rows_omitted: NotRequired[int]
    fork: Required[ForkNoticeKind]
    injected_rows_carried: NotRequired[int]
    injected_rows_removed: NotRequired[int]
    instructions_added: NotRequired[list[InstructionKeyRef]]
    instructions_carried: NotRequired[list[InstructionKeyRef]]
    instructions_removed: NotRequired[list[InstructionKeyRef]]
    skills_carried: NotRequired[list[SkillKey]]
    skills_removed: NotRequired[list[SkillKey]]
    source: Required[ForkNoticeSource]
    source_system_prompt: Required[ForkNoticeSystemPrompt]
    summary: Required[str]
    tools: Required[ForkNoticeTools]
    type: Required[Literal['fork_boundary']]

class SystemNoticeBlockUnknown(TypedDict, total=False):
    payload: NotRequired[Any]
    summary: NotRequired[Optional[str]]
    type: Required[Literal['unknown']]

SystemNoticeBlock = SystemNoticeBlockComms | SystemNoticeBlockExternalEvent | SystemNoticeBlockToolConfig | SystemNoticeBlockMcp | SystemNoticeBlockBackgroundJob | SystemNoticeBlockAuth | SystemNoticeBlockRuntimeNotice | SystemNoticeBlockToolProcessInterrupted | SystemNoticeBlockForkBoundary | SystemNoticeBlockUnknown

# Typed system notice content carried in the transcript.
SystemNoticeKind = Literal['generic', 'comms', 'external_event', 'mcp_pending', 'mcp', 'background_job', 'tool_scope', 'tool_scope_warning'] | Literal['auth_reauth_required'] | Literal['tool_process_recovery']

# Stable host-chosen identity for one replaceable system-prompt slot.
#
# The key is domain identity, not an idempotency token. Every explicit
# update for the same key advances its [`SystemPromptVersion`], while
# unrelated ordinary System messages remain unkeyed ordered transcript
# events.
SystemPromptKey = str

# Monotonic version of one keyed system-prompt slot.
#
# Version zero is unrepresentable. A host's first explicit adoption or
# replacement mints version one; later explicit updates increment it.
SystemPromptVersion = int

@dataclass
class SystemPromptVersionIdentity:
    """Typed identity carried by one durable versioned System row."""
    key: SystemPromptKey
    version: SystemPromptVersion


# Typed transcript role for a user-channel message.
#
# This is the canonical replacement for `[Context compacted]` string-prefix
# folklore in the transcript-continuity save-guard. A user message produced as
# a runtime compaction boundary carries [`TranscriptUserRole::CompactionSummary`];
# everything else stays [`TranscriptUserRole::Conversational`]. The producer of
# the compaction summary sets this typed marker; the save-guard reads the typed
# field instead of classifying the rendered message body by content.
TranscriptUserRole = Literal['conversational', 'compaction_summary', 'injected_context']

# Fork transcript replacement helper type for AssistantImageId.
AssistantImageId = str

@dataclass
class BlobRef:
    """Durable image reference owned by transcript/runtime state."""
    blob_id: BlobId
    media_type: str


@dataclass
class GeminiImageMetadata:
    """Fork transcript replacement helper type for GeminiImageMetadata."""
    target_model: str
    continuity_ref: Optional[str] = None
    response_id: Optional[str] = None


@dataclass
class OpenAiImageMetadata:
    """Fork transcript replacement helper type for OpenAiImageMetadata."""
    target_model: str
    image_generation_call_id: Optional[str] = None
    response_id: Optional[str] = None


# Fork transcript replacement helper type for ProviderImageMetadata.
class ProviderImageMetadataNotEmitted(TypedDict, total=False):
    provider: Required[Literal['not_emitted']]

class ProviderImageMetadataOpenai(TypedDict, total=False):
    image_generation_call_id: NotRequired[Optional[str]]
    response_id: NotRequired[Optional[str]]
    target_model: Required[str]
    provider: Required[Literal['openai']]

class ProviderImageMetadataGemini(TypedDict, total=False):
    continuity_ref: NotRequired[Optional[str]]
    response_id: NotRequired[Optional[str]]
    target_model: Required[str]
    provider: Required[Literal['gemini']]

ProviderImageMetadata = ProviderImageMetadataNotEmitted | ProviderImageMetadataOpenai | ProviderImageMetadataGemini

@dataclass
class PromptText:
    """Fork transcript replacement helper type for PromptText."""
    content: str


# Fork transcript replacement helper type for RevisedPromptSource.
RevisedPromptSource = Literal['provider', 'meerkat_projection']

# Fork transcript replacement helper type for RevisedPromptDisposition.
class RevisedPromptDispositionNotRequested(TypedDict, total=False):
    disposition: Required[Literal['not_requested']]

class RevisedPromptDispositionUnsupportedByBackend(TypedDict, total=False):
    disposition: Required[Literal['unsupported_by_backend']]

class RevisedPromptDispositionUnchanged(TypedDict, total=False):
    disposition: Required[Literal['unchanged']]

class RevisedPromptDispositionRevised(TypedDict, total=False):
    disposition: Required[Literal['revised']]
    source: Required[RevisedPromptSource]
    text: Required[PromptText]

RevisedPromptDisposition = RevisedPromptDispositionNotRequested | RevisedPromptDispositionUnsupportedByBackend | RevisedPromptDispositionUnchanged | RevisedPromptDispositionRevised

# Responses assistant-message phase, distinct from reasoning metadata.
OpenAiAssistantPhase = Literal['commentary', 'final_answer']

# Wire projection of `meerkat_core::ServerToolKind`.
#
# Mirrors the typed semantic owner of a provider-executed tool. The core enum
# is `#[non_exhaustive]`; a future semantic kind that lacks an explicit arm in
# the forward `From` surfaces as `Unknown { debug }` rather than silently
# collapsing into a plausible-but-wrong kind. SDK consumers route on the
# `kind` discriminator and treat `unknown` as unrecognized.
#
# **When a new core variant is added, add an explicit arm in the forward
# `From` impl above the wildcard — `Unknown` is the floor, not the
# destination.**
class WireServerToolKindWebSearch(TypedDict, total=False):
    kind: Required[Literal['web_search']]

class WireServerToolKindGoogleSearch(TypedDict, total=False):
    kind: Required[Literal['google_search']]

class WireServerToolKindProviderNative(TypedDict, total=False):
    kind: Required[Literal['provider_native']]
    name: Required[str]

class WireServerToolKindUnknown(TypedDict, total=False):
    debug: Required[str]
    kind: Required[Literal['unknown']]

WireServerToolKind = WireServerToolKindWebSearch | WireServerToolKindGoogleSearch | WireServerToolKindProviderNative | WireServerToolKindUnknown

# Public transcript message accepted by same-session rewrite APIs.
class TranscriptRewriteMessageSystem(TypedDict, total=False):
    content: Required[str]
    created_at: NotRequired[Optional[str]]
    prompt_version: NotRequired[Optional[SystemPromptVersionIdentity]]
    role: Required[Literal['system']]

class TranscriptRewriteMessageSystemNotice(TypedDict, total=False):
    blocks: NotRequired[list[SystemNoticeBlock]]
    body: NotRequired[Optional[str]]
    created_at: NotRequired[Optional[str]]
    kind: Required[SystemNoticeKind]
    role: Required[Literal['system_notice']]

class TranscriptRewriteMessageUser(TypedDict, total=False):
    content: Required[WireContentInput]
    created_at: NotRequired[Optional[str]]
    role: Required[Literal['user']]
    transcript_role: NotRequired[TranscriptUserRole]

class TranscriptRewriteMessageBlockAssistant(TypedDict, total=False):
    blocks: Required[list[WireAssistantBlock]]
    created_at: NotRequired[Optional[str]]
    role: Required[Literal['block_assistant']]
    stop_reason: NotRequired[Optional[WireStopReason]]

class TranscriptRewriteMessageToolResults(TypedDict, total=False):
    created_at: NotRequired[Optional[str]]
    results: Required[list[WireToolResult]]
    role: Required[Literal['tool_results']]

TranscriptRewriteMessage = TranscriptRewriteMessageSystem | TranscriptRewriteMessageSystemNotice | TranscriptRewriteMessageUser | TranscriptRewriteMessageBlockAssistant | TranscriptRewriteMessageToolResults

# Typed wire mirror of [`meerkat_core::TranscriptReplacement`].
#
# R-#87 (P3 dogma): `ForkSessionReplaceParams.replacement` previously carried
# the core `TranscriptReplacement` directly with a
# `#[schemars(with = "serde_json::Value")]` override, so the emitted JSON
# schema collapsed to a bare `Value` (artifacts/schemas/params.json) and the
# SDK codegen saw an untyped bag. The core enum cannot derive `JsonSchema`
# directly: it embeds `Message` and `AssistantBlock`, neither of which has a
# `JsonSchema` impl in `meerkat-core` (and `Message::BlockAssistant` carries
# `Box<RawValue>` tool-call args).
#
# This wire mirror is schema-emittable because it is built entirely from
# types that already carry `JsonSchema` derives in this module:
# [`TranscriptRewriteMessage`] (the public message shape, with its own
# `into_core`), [`WireContentBlock`], and [`WireAssistantBlock`]. Conversion
# into the core enum is fallible — every inner conversion already returns a
# typed [`WireConversionError`](crate::wire::error::WireConversionError), so
# malformed payloads surface a typed parse fault at the boundary rather than
# being smuggled through as an opaque `Value`.
#
# The serde tag/rename mirror the core enum (`#[serde(tag = "type",
# rename_all = "snake_case")]`) so the wire bytes are unchanged: the only
# observable delta is that the schema is now the closed enum.
class WireTranscriptReplacementMessage(TypedDict, total=False):
    message: Required[TranscriptRewriteMessage]
    type: Required[Literal['message']]

class WireTranscriptReplacementUserContentBlock(TypedDict, total=False):
    block: Required[WireContentBlock]
    block_index: Required[int]
    type: Required[Literal['user_content_block']]

class WireTranscriptReplacementAssistantBlock(TypedDict, total=False):
    block: Required[WireAssistantBlock]
    block_index: Required[int]
    type: Required[Literal['assistant_block']]

class WireTranscriptReplacementToolResultContentBlock(TypedDict, total=False):
    block: Required[WireContentBlock]
    block_index: Required[int]
    result_index: Required[int]
    type: Required[Literal['tool_result_content_block']]

WireTranscriptReplacement = WireTranscriptReplacementMessage | WireTranscriptReplacementUserContentBlock | WireTranscriptReplacementAssistantBlock | WireTranscriptReplacementToolResultContentBlock

# Machine-owned image operation phase.
class WireImageOperationPhaseRequested(TypedDict, total=False):
    phase: Required[Literal['requested']]

class WireImageOperationPhaseValidating(TypedDict, total=False):
    phase: Required[Literal['validating']]

class WireImageOperationPhaseAwaitingApproval(TypedDict, total=False):
    approval_id: Required[str]
    phase: Required[Literal['awaiting_approval']]

class WireImageOperationPhasePlanResolved(TypedDict, total=False):
    phase: Required[Literal['plan_resolved']]

class WireImageOperationPhaseProjectionSnapshotted(TypedDict, total=False):
    phase: Required[Literal['projection_snapshotted']]

class WireImageOperationPhaseScopedOverrideActive(TypedDict, total=False):
    phase: Required[Literal['scoped_override_active']]

class WireImageOperationPhaseProviderCallInFlight(TypedDict, total=False):
    phase: Required[Literal['provider_call_in_flight']]

class WireImageOperationPhaseProviderResultCaptured(TypedDict, total=False):
    phase: Required[Literal['provider_result_captured']]

class WireImageOperationPhaseBlobCommitPending(TypedDict, total=False):
    phase: Required[Literal['blob_commit_pending']]

class WireImageOperationPhaseResultCommitted(TypedDict, total=False):
    phase: Required[Literal['result_committed']]

class WireImageOperationPhaseRestoringScopedOverride(TypedDict, total=False):
    phase: Required[Literal['restoring_scoped_override']]

class WireImageOperationPhaseTerminal(TypedDict, total=False):
    phase: Required[Literal['terminal']]
    terminal: Required[dict[str, Any]]

WireImageOperationPhase = WireImageOperationPhaseRequested | WireImageOperationPhaseValidating | WireImageOperationPhaseAwaitingApproval | WireImageOperationPhasePlanResolved | WireImageOperationPhaseProjectionSnapshotted | WireImageOperationPhaseScopedOverrideActive | WireImageOperationPhaseProviderCallInFlight | WireImageOperationPhaseProviderResultCaptured | WireImageOperationPhaseBlobCommitPending | WireImageOperationPhaseResultCommitted | WireImageOperationPhaseRestoringScopedOverride | WireImageOperationPhaseTerminal

# Model recommendation tier.
WireModelTier = Literal['recommended', 'supported']

# Request command carried inside public `comms/send` surfaces.
class CommsCommandInput(TypedDict, total=False):
    allow_self_session: NotRequired[Optional[bool]]
    blocks: NotRequired[Optional[list[ContentBlock]]]
    body: Required[str]
    handling_mode: NotRequired[Optional[HandlingMode]]
    kind: Required[Literal['input']]
    source: NotRequired[Optional[Literal['tcp', 'uds', 'stdin', 'webhook', 'rpc']]]
    stream: NotRequired[Optional[Literal['none', 'reserve_interaction']]]

class CommsCommandPeerMessage(TypedDict, total=False):
    blocks: NotRequired[Optional[list[ContentBlock]]]
    body: Required[str]
    content_taint: NotRequired[Optional[SendTaintOverride]]
    handling_mode: NotRequired[Optional[HandlingMode]]
    kind: Required[Literal['peer_message']]
    to: Required[PeerId]

class CommsCommandPeerLifecycle(TypedDict, total=False):
    kind: Required[Literal['peer_lifecycle']]
    lifecycle_kind: Required[Literal['mob.peer_added', 'mob.peer_retired', 'mob.peer_unwired'] | Literal['mob.dismiss'] | Literal['mob.kickoff_pending'] | Literal['mob.kickoff_starting'] | Literal['mob.kickoff_started'] | Literal['mob.kickoff_callback_pending'] | Literal['mob.kickoff_failed'] | Literal['mob.kickoff_cancelled']]
    params: Required[CommsPeerLifecycleParams]
    to: Required[PeerId]

class CommsCommandPeerRequest(TypedDict, total=False):
    blocks: NotRequired[Optional[list[ContentBlock]]]
    content_taint: NotRequired[Optional[SendTaintOverride]]
    handling_mode: NotRequired[Optional[HandlingMode]]
    intent: Required[CommsPeerRequestIntent]
    kind: Required[Literal['peer_request']]
    params: Required[CommsPeerRequestParams]
    stream: NotRequired[Optional[Literal['none', 'reserve_interaction']]]
    to: Required[PeerId]

class CommsCommandPeerResponse(TypedDict, total=False):
    blocks: NotRequired[Optional[list[ContentBlock]]]
    content_taint: NotRequired[Optional[SendTaintOverride]]
    handling_mode: NotRequired[Optional[HandlingMode]]
    in_reply_to: Required[InteractionId]
    kind: Required[Literal['peer_response']]
    result: NotRequired[Optional[CommsPeerResponseResult]]
    status: Required[Literal['accepted', 'completed', 'failed']]
    to: Required[PeerId]

CommsCommandRequest = CommsCommandInput | CommsCommandPeerMessage | CommsCommandPeerLifecycle | CommsCommandPeerRequest | CommsCommandPeerResponse

# One-time bootstrap proof exchanged between a mob supervisor and a
# member runtime on initial bind.
#
# Transparent over the wire (`#[serde(transparent)]` — a bare JSON string),
# but carries a redacting `Debug` impl and has no `Display` impl so the
# raw secret cannot accidentally land in logs or panic messages. Treat it
# like an API key: read `as_str()` only at the comms/transport boundary.
BridgeBootstrapToken = str

# A typed command sent from a supervisor to a member runtime, a mob host
# daemon (host-addressed family), or — for exactly one family
# (`MemberOperatorRequest`) — from a member host to the controlling host.
#
# The full `PartialEq + Eq` chain is load-bearing: the comms envelope
# enums (`CommsPeerRequestParams` et al.) derive `Eq` over this type.
# Opaque JSON in payloads therefore rides [`WireOpaqueJson`], never a
# bare `serde_json::Value`.
class BridgeCommandBindMember(TypedDict, total=False):
    bootstrap_token: Required[BridgeBootstrapToken]
    command: Required[Literal['bind_member']]
    epoch: Required[int]
    expected_address: Required[str]
    expected_peer_id: Required[str]
    member: Required[dict[str, Any]]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandAuthorizeSupervisor(TypedDict, total=False):
    command: Required[Literal['authorize_supervisor']]
    epoch: Required[int]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandRevokeSupervisor(TypedDict, total=False):
    command: Required[Literal['revoke_supervisor']]
    epoch: Required[int]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandDeliverMemberInput(TypedDict, total=False):
    bounded_result_spec: NotRequired[Optional[dict[str, Any]]]
    command: Required[Literal['deliver_member_input']]
    content: Required[ContentInput]
    epoch: Required[int]
    expected_member: NotRequired[Optional[BridgeMemberIncarnation]]
    handling_mode: Required[HandlingMode]
    injected_context: NotRequired[list[ContentInput]]
    input_id: Required[str]
    objective_id: NotRequired[Optional[str]]
    outcome_tracking: NotRequired[Optional[Literal['interaction']]]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]
    system_prompt: NotRequired[Optional[str]]
    transcript_interaction_id: NotRequired[Optional[str]]
    transient_turn_context: NotRequired[Optional[str]]
    turn: NotRequired[Optional[BridgeTurnDirective]]

class BridgeCommandObserveMember(TypedDict, total=False):
    command: Required[Literal['observe_member']]
    epoch: Required[int]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandInterruptMember(TypedDict, total=False):
    command: Required[Literal['interrupt_member']]
    epoch: Required[int]
    expected_member: NotRequired[Optional[BridgeMemberIncarnation]]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandHardCancelMember(TypedDict, total=False):
    command: Required[Literal['hard_cancel_member']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    expected_run_id: Required[RunId]
    operation_id: Required[OperationId]
    protocol_version: Required[BridgeProtocolVersion]
    reason: Required[str]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandCancelTrackedMemberInput(TypedDict, total=False):
    command: Required[Literal['cancel_tracked_member_input']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    input_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandStopMemberRun(TypedDict, total=False):
    command: Required[Literal['stop_member_run']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    expected_run_id: Required[RunId]
    operation_id: Required[OperationId]
    protocol_version: Required[BridgeProtocolVersion]
    reason: Required[str]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandHoldRunStarts(TypedDict, total=False):
    cancel_current_run: NotRequired[bool]
    command: Required[Literal['hold_run_starts']]
    epoch: Required[int]
    expected_member: NotRequired[Optional[BridgeMemberIncarnation]]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandReleaseRunStarts(TypedDict, total=False):
    command: Required[Literal['release_run_starts']]
    epoch: Required[int]
    expected_member: NotRequired[Optional[BridgeMemberIncarnation]]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandRetireMember(TypedDict, total=False):
    command: Required[Literal['retire_member']]
    epoch: Required[int]
    member_fence: Required[dict[str, Any]]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandDestroyMember(TypedDict, total=False):
    command: Required[Literal['destroy_member']]
    epoch: Required[int]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandWireMember(TypedDict, total=False):
    command: Required[Literal['wire_member']]
    epoch: Required[int]
    mob_peer_overlay: NotRequired[Optional[BridgeMobPeerOverlayHandoff]]
    peer_spec: Required[BridgePeerSpec]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandUnwireMember(TypedDict, total=False):
    command: Required[Literal['unwire_member']]
    epoch: Required[int]
    mob_peer_overlay: NotRequired[Optional[BridgeMobPeerOverlayHandoff]]
    peer_spec: Required[BridgePeerSpec]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandDeclareMemberOutboundTaint(TypedDict, total=False):
    command: Required[Literal['declare_member_outbound_taint']]
    epoch: Required[int]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]
    taint: NotRequired[Optional[SenderContentTaint]]
    target: NotRequired[Optional[BridgeOutboundTaintTarget]]

class BridgeCommandReadMemberHistory(TypedDict, total=False):
    command: Required[Literal['read_member_history']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    from_index: NotRequired[Optional[int]]
    limit: NotRequired[Optional[int]]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandPollMemberEvents(TypedDict, total=False):
    command: Required[Literal['poll_member_events']]
    cursor: Required[BridgeEventCursor]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    max: NotRequired[Optional[int]]
    max_outcomes: NotRequired[Optional[int]]
    outcome_acks: NotRequired[list[BridgeTurnOutcomeAck]]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]
    wait_ms: NotRequired[Optional[int]]

class BridgeCommandOpenMemberLiveChannel(TypedDict, total=False):
    command: Required[Literal['open_member_live_channel']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]
    transport: NotRequired[Optional[LiveOpenTransport]]
    turning_mode: NotRequired[Optional[RealtimeTurningMode]]

class BridgeCommandCloseMemberLiveChannel(TypedDict, total=False):
    channel_id: Required[str]
    command: Required[Literal['close_member_live_channel']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandMemberLiveChannelStatus(TypedDict, total=False):
    channel_id: NotRequired[Optional[str]]
    command: Required[Literal['member_live_channel_status']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandControlMemberLiveChannel(TypedDict, total=False):
    channel_id: Required[str]
    command: Required[Literal['control_member_live_channel']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]
    verb: Required[BridgeLiveControlVerb]

class BridgeCommandBindHost(TypedDict, total=False):
    binding_generation: Required[int]
    bootstrap_proof: Required[str]
    command: Required[Literal['bind_host']]
    delegated_bootstrap_proof: NotRequired[Optional[str]]
    epoch: Required[int]
    expected_address: Required[str]
    expected_host_peer_id: Required[str]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    required_capabilities: Required[BridgeHostCapabilityRequirements]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandRebindHost(TypedDict, total=False):
    binding_generation: Required[int]
    command: Required[Literal['rebind_host']]
    epoch: Required[int]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    required_capabilities: Required[BridgeHostCapabilityRequirements]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandRevokeHost(TypedDict, total=False):
    binding_generation: Required[int]
    command: Required[Literal['revoke_host']]
    epoch: Required[int]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandMaterializeMember(TypedDict, total=False):
    binding_generation: Required[int]
    command: Required[Literal['materialize_member']]
    epoch: Required[int]
    fence_token: Required[int]
    forked_participant_attachment: NotRequired[Optional[dict[str, Any]]]
    generation: Required[int]
    instruction_target: NotRequired[Optional[dict[str, Any]]]
    launch: Required[dict[str, Literal['fresh']] | dict[str, Any]]
    prompt_context_fork: NotRequired[Optional[dict[str, Any]]]
    protocol_version: Required[BridgeProtocolVersion]
    report_adopted_first_turn: NotRequired[bool]
    spec: Required[dict[str, Any]]
    spec_digest: Required[str]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandReleaseMember(TypedDict, total=False):
    agent_identity: Required[str]
    binding_generation: Required[int]
    command: Required[Literal['release_member']]
    epoch: Required[int]
    fence_token: Required[int]
    generation: Required[int]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandInstallPeerTrust(TypedDict, total=False):
    agent_identity: Required[str]
    binding_generation: Required[int]
    command: Required[Literal['install_peer_trust']]
    epoch: Required[int]
    mob_id: Required[str]
    peer: Required[BridgePeerSpec]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandRemovePeerTrust(TypedDict, total=False):
    agent_identity: Required[str]
    binding_generation: Required[int]
    command: Required[Literal['remove_peer_trust']]
    epoch: Required[int]
    mob_id: Required[str]
    peer: Required[BridgePeerSpec]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandHostStatus(TypedDict, total=False):
    binding_generation: Required[int]
    command: Required[Literal['host_status']]
    epoch: Required[int]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandIssueHostBindingDescriptor(TypedDict, total=False):
    binding_generation: Required[int]
    command: Required[Literal['issue_host_binding_descriptor']]
    epoch: Required[int]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]
    target_mob_id: Required[str]
    target_supervisor: Required[BridgePeerSpec]

class BridgeCommandMemberOperatorRequest(TypedDict, total=False):
    agent_identity: Required[str]
    command: Required[Literal['member_operator_request']]
    op: Required[dict[str, Any] | dict[str, Literal['list_members']] | dict[str, Literal['mob_list_flows']]]
    protocol_version: Required[BridgeProtocolVersion]
    request_id: Required[str]
    requester_fence_token: Required[int]
    requester_generation: Required[int]
    requester_host_binding_generation: Required[int]
    requester_host_id: Required[str]
    requester_member_session_id: Required[str]

class BridgeCommandObserveSupervisorRotation(TypedDict, total=False):
    command: Required[Literal['observe_supervisor_rotation']]
    hold_until_terminal_ms: NotRequired[Optional[int]]
    observer: Required[BridgePeerSpec]
    observer_epoch: Required[int]
    operation_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]

class BridgeCommandCreateForkedParticipant(TypedDict, total=False):
    binding_generation: Required[int]
    command: Required[Literal['create_forked_participant']]
    epoch: Required[int]
    inherited_instructions: NotRequired[Optional[Literal['require_explicit_activation', 'reactivate_inherited', 'refuse']]]
    prefix_message_count: NotRequired[Optional[int]]
    protocol_version: Required[BridgeProtocolVersion]
    request_id: Required[str]
    reuse: Required[dict[str, Literal['one_shot']] | dict[str, Any]]
    scope: Required[Literal['invoke', 'observe', 'invoke_and_observe']]
    source_member: Required[BridgeMemberIncarnation]
    supervisor: Required[BridgePeerSpec]
    ttl_millis: Required[int]

class BridgeCommandRevokeForkedParticipant(TypedDict, total=False):
    binding_generation: Required[int]
    capability: Required[dict[str, Any]]
    command: Required[Literal['revoke_forked_participant']]
    epoch: Required[int]
    protocol_version: Required[BridgeProtocolVersion]
    source_member: Required[BridgeMemberIncarnation]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandHostFeatures(TypedDict, total=False):
    binding_generation: Required[int]
    command: Required[Literal['host_features']]
    epoch: Required[int]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandReadMemberVisibleTools(TypedDict, total=False):
    command: Required[Literal['read_member_visible_tools']]
    epoch: Required[int]
    expected_member: Required[BridgeMemberIncarnation]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandRecordMemberInstructionTarget(TypedDict, total=False):
    binding_generation: Required[int]
    command: Required[Literal['record_member_instruction_target']]
    epoch: Required[int]
    member: Required[BridgeMemberIncarnation]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]
    target: Required[dict[str, Any]]

class BridgeCommandReleaseMemberInstructionTarget(TypedDict, total=False):
    agent_identity: Required[str]
    binding_generation: Required[int]
    command: Required[Literal['release_member_instruction_target']]
    epoch: Required[int]
    member_session_id: Required[str]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

class BridgeCommandQuiesceMember(TypedDict, total=False):
    agent_identity: Required[str]
    binding_generation: Required[int]
    command: Required[Literal['quiesce_member']]
    epoch: Required[int]
    fence_token: Required[int]
    generation: Required[int]
    mob_id: Required[str]
    protocol_version: Required[BridgeProtocolVersion]
    supervisor: Required[BridgePeerSpec]

BridgeCommand = BridgeCommandBindMember | BridgeCommandAuthorizeSupervisor | BridgeCommandRevokeSupervisor | BridgeCommandDeliverMemberInput | BridgeCommandObserveMember | BridgeCommandInterruptMember | BridgeCommandHardCancelMember | BridgeCommandCancelTrackedMemberInput | BridgeCommandStopMemberRun | BridgeCommandHoldRunStarts | BridgeCommandReleaseRunStarts | BridgeCommandRetireMember | BridgeCommandDestroyMember | BridgeCommandWireMember | BridgeCommandUnwireMember | BridgeCommandDeclareMemberOutboundTaint | BridgeCommandReadMemberHistory | BridgeCommandPollMemberEvents | BridgeCommandOpenMemberLiveChannel | BridgeCommandCloseMemberLiveChannel | BridgeCommandMemberLiveChannelStatus | BridgeCommandControlMemberLiveChannel | BridgeCommandBindHost | BridgeCommandRebindHost | BridgeCommandRevokeHost | BridgeCommandMaterializeMember | BridgeCommandReleaseMember | BridgeCommandInstallPeerTrust | BridgeCommandRemovePeerTrust | BridgeCommandHostStatus | BridgeCommandIssueHostBindingDescriptor | BridgeCommandMemberOperatorRequest | BridgeCommandObserveSupervisorRotation | BridgeCommandCreateForkedParticipant | BridgeCommandRevokeForkedParticipant | BridgeCommandHostFeatures | BridgeCommandReadMemberVisibleTools | BridgeCommandRecordMemberInstructionTarget | BridgeCommandReleaseMemberInstructionTarget | BridgeCommandQuiesceMember

# Outcome of a delivery attempt.
class BridgeDeliveryOutcomeAccepted(TypedDict, total=False):
    outcome: Required[Literal['accepted']]

class BridgeDeliveryOutcomeDeduplicated(TypedDict, total=False):
    existing_input_id: Required[str]
    outcome: Required[Literal['deduplicated']]

class BridgeDeliveryOutcomeRejected(TypedDict, total=False):
    cause: Required[BridgeDeliveryRejectionCause]
    outcome: Required[Literal['rejected']]
    reason: Required[str]

BridgeDeliveryOutcome = BridgeDeliveryOutcomeAccepted | BridgeDeliveryOutcomeDeduplicated | BridgeDeliveryOutcomeRejected

# Typed vocabulary for why member input delivery was rejected.
#
# This mirrors the runtime accept-boundary rejection vocabulary at the
# bridge wire boundary. Callers should branch on this typed cause and treat
# the sibling `reason` string on [`BridgeDeliveryOutcome::Rejected`] as
# operator-facing presentation only.
class BridgeDeliveryRejectionCauseNotReady(TypedDict, total=False):
    kind: Required[Literal['not_ready']]
    state: Required[BridgeMemberRuntimeState]

class BridgeDeliveryRejectionCauseDurabilityViolation(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['durability_violation']]

class BridgeDeliveryRejectionCausePeerHandlingModeInvalid(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['peer_handling_mode_invalid']]

class BridgeDeliveryRejectionCauseInternal(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['internal']]

class BridgeDeliveryRejectionCauseTurnDirectiveUnsupported(TypedDict, total=False):
    detail: Required[str]
    kind: Required[Literal['turn_directive_unsupported']]

class BridgeDeliveryRejectionCauseOutcomeJournalFull(TypedDict, total=False):
    kind: Required[Literal['outcome_journal_full']]
    limit: Required[int]
    retained: Required[int]

class BridgeDeliveryRejectionCauseStaleMemberIncarnation(TypedDict, total=False):
    current: Required[BridgeMemberIncarnation]
    kind: Required[Literal['stale_member_incarnation']]

class BridgeDeliveryRejectionCauseStaleMemberResidency(TypedDict, total=False):
    current: NotRequired[Optional[BridgeMemberIncarnation]]
    expected: Required[BridgeMemberIncarnation]
    kind: Required[Literal['stale_member_residency']]

BridgeDeliveryRejectionCause = BridgeDeliveryRejectionCauseNotReady | BridgeDeliveryRejectionCauseDurabilityViolation | BridgeDeliveryRejectionCausePeerHandlingModeInvalid | BridgeDeliveryRejectionCauseInternal | BridgeDeliveryRejectionCauseTurnDirectiveUnsupported | BridgeDeliveryRejectionCauseOutcomeJournalFull | BridgeDeliveryRejectionCauseStaleMemberIncarnation | BridgeDeliveryRejectionCauseStaleMemberResidency

# Wire projection of a member's runtime state.
BridgeMemberRuntimeState = Literal['initializing', 'idle', 'attached', 'running', 'retired', 'stopped', 'destroyed']

# Connectivity class observed for the bridged member runtime.
BridgePeerConnectivity = Literal['reachable', 'unreachable', 'unknown']

# A supported supervisor bridge wire protocol version.
#
# The JSON representation remains the historic integer so persisted records
# and wire payloads do not change shape. Construction is intentionally routed
# through this type so unsupported values fail at serde/TryFrom boundaries
# instead of being carried deeper as raw integers.
BridgeProtocolVersion = int

# Typed vocabulary for why a bridge command was rejected.
#
# Callers branch on the typed `cause` to drive recovery logic; the
# accompanying `reason` string is for operator diagnostics only and must
# not be pattern-matched. Reserve `Internal` for true invariant
# violations — ordinary validation failures get a specific cause.
#
# Not `Copy` since V4: several causes carry typed detail payloads.
class BridgeRejectionCauseStaleCursorPayload(TypedDict, total=False):
    generation: Required[int]
    watermark: Required[int]

class BridgeRejectionCauseStaleCursor(TypedDict, total=False):
    stale_cursor: Required[BridgeRejectionCauseStaleCursorPayload]

class BridgeRejectionCauseOversizedEventPayload(TypedDict, total=False):
    durable_seq: Required[int]
    encoded_bytes: Required[int]
    generation: Required[int]
    max_bytes: Required[int]
    next_seq: Required[int]

class BridgeRejectionCauseOversizedEvent(TypedDict, total=False):
    oversized_event: Required[BridgeRejectionCauseOversizedEventPayload]

class BridgeRejectionCauseHistoryRowTooLargePayload(TypedDict, total=False):
    encoded_bytes: Required[int]
    index: Required[int]
    max_bytes: Required[int]

class BridgeRejectionCauseHistoryRowTooLarge(TypedDict, total=False):
    history_row_too_large: Required[BridgeRejectionCauseHistoryRowTooLargePayload]

class BridgeRejectionCauseRuntimeRetirementInProgressPayload(TypedDict, total=False):
    stage: Required[str]

class BridgeRejectionCauseRuntimeRetirementInProgress(TypedDict, total=False):
    runtime_retirement_in_progress: Required[BridgeRejectionCauseRuntimeRetirementInProgressPayload]

class BridgeRejectionCauseScopeDeniedPayload(TypedDict, total=False):
    presented: Required[list[WireControlScope]]
    required: Required[WireControlScope]

class BridgeRejectionCauseScopeDenied(TypedDict, total=False):
    scope_denied: Required[BridgeRejectionCauseScopeDeniedPayload]

class BridgeRejectionCauseMaterializeBuildRejectedPayload(TypedDict, total=False):
    cause: Required[MemberBuildRejection]

class BridgeRejectionCauseMaterializeBuildRejected(TypedDict, total=False):
    materialize_build_rejected: Required[BridgeRejectionCauseMaterializeBuildRejectedPayload]

class BridgeRejectionCauseModelUnresolvablePayload(TypedDict, total=False):
    model: Required[str]

class BridgeRejectionCauseModelUnresolvable(TypedDict, total=False):
    model_unresolvable: Required[BridgeRejectionCauseModelUnresolvablePayload]

class BridgeRejectionCauseAuthBindingUnresolvablePayload(TypedDict, total=False):
    binding: Required[str]
    realm: Required[str]

class BridgeRejectionCauseAuthBindingUnresolvable(TypedDict, total=False):
    auth_binding_unresolvable: Required[BridgeRejectionCauseAuthBindingUnresolvablePayload]

class BridgeRejectionCauseMcpCommandMissingPayload(TypedDict, total=False):
    server: Required[str]

class BridgeRejectionCauseMcpCommandMissing(TypedDict, total=False):
    mcp_command_missing: Required[BridgeRejectionCauseMcpCommandMissingPayload]

class BridgeRejectionCauseEnvKeyMissingPayload(TypedDict, total=False):
    key: Required[str]

class BridgeRejectionCauseEnvKeyMissing(TypedDict, total=False):
    env_key_missing: Required[BridgeRejectionCauseEnvKeyMissingPayload]

class BridgeRejectionCauseHostEngineVersionChangedPayload(TypedDict, total=False):
    bound: Required[str]
    reported: Required[str]

class BridgeRejectionCauseHostEngineVersionChanged(TypedDict, total=False):
    host_engine_version_changed: Required[BridgeRejectionCauseHostEngineVersionChangedPayload]

class BridgeRejectionCauseModelNotRealtimePayload(TypedDict, total=False):
    model: Required[str]
    provider: Required[str]

class BridgeRejectionCauseModelNotRealtime(TypedDict, total=False):
    model_not_realtime: Required[BridgeRejectionCauseModelNotRealtimePayload]

class BridgeRejectionCauseLiveAdapterUnavailablePayload(TypedDict, total=False):
    provider: Required[str]

class BridgeRejectionCauseLiveAdapterUnavailable(TypedDict, total=False):
    live_adapter_unavailable: Required[BridgeRejectionCauseLiveAdapterUnavailablePayload]

class BridgeRejectionCauseLiveTransportUnsupportedPayload(TypedDict, total=False):
    requested: Required[str]

class BridgeRejectionCauseLiveTransportUnsupported(TypedDict, total=False):
    live_transport_unsupported: Required[BridgeRejectionCauseLiveTransportUnsupportedPayload]

class BridgeRejectionCauseCapabilityMissingPayload(TypedDict, total=False):
    capability: Required[str]

class BridgeRejectionCauseCapabilityMissing(TypedDict, total=False):
    capability_missing: Required[BridgeRejectionCauseCapabilityMissingPayload]

class BridgeRejectionCauseSessionOwnershipConflictPayload(TypedDict, total=False):
    session_id: Required[str]

class BridgeRejectionCauseSessionOwnershipConflict(TypedDict, total=False):
    session_ownership_conflict: Required[BridgeRejectionCauseSessionOwnershipConflictPayload]

class BridgeRejectionCauseForkInstructionRefusedPayload(TypedDict, total=False):
    refusal: Required[ForkInstructionRefusal]

class BridgeRejectionCauseForkInstructionRefused(TypedDict, total=False):
    fork_instruction_refused: Required[BridgeRejectionCauseForkInstructionRefusedPayload]

class BridgeRejectionCauseInstructionTargetRefusedPayload(TypedDict, total=False):
    code: Required[Literal['invalid_request', 'digest_mismatch', 'stale_revision', 'revision_conflict', 'unknown_slot', 'slot_limit_exceeded', 'body_too_large', 'active_set_budget_exceeded', 'owned_by_mob', 'owned_by_session', 'owned_by_other_mob', 'slot_managed_by_activation', 'durability_unavailable', 'mob_terminal', 'malformed_instruction_history', 'prepared_authorization_required']]

class BridgeRejectionCauseInstructionTargetRefused(TypedDict, total=False):
    instruction_target_refused: Required[BridgeRejectionCauseInstructionTargetRefusedPayload]

BridgeRejectionCause = Literal['forked_participant_not_found'] | Literal['forked_participant_tampered'] | Literal['forked_participant_expired'] | Literal['forked_participant_revoked'] | Literal['forked_participant_exhausted'] | Literal['forked_participant_busy'] | Literal['forked_participant_source_mismatch'] | Literal['forked_participant_route_mismatch'] | Literal['not_bound'] | Literal['stale_supervisor'] | Literal['sender_mismatch'] | Literal['already_bound'] | Literal['invalid_bootstrap_token'] | Literal['unsupported_protocol_version'] | Literal['forked_participant_protocol_unsupported'] | Literal['forked_participant_cleanup_debt'] | Literal['invalid_supervisor_spec'] | Literal['invalid_peer_spec'] | Literal['address_mismatch'] | Literal['unsupported'] | Literal['internal'] | Literal['bind_admission_outcome_unknown'] | Literal['stale_fence'] | BridgeRejectionCauseStaleCursor | BridgeRejectionCauseOversizedEvent | BridgeRejectionCauseHistoryRowTooLarge | Literal['unavailable'] | BridgeRejectionCauseRuntimeRetirementInProgress | BridgeRejectionCauseScopeDenied | Literal['spec_digest_mismatch'] | BridgeRejectionCauseMaterializeBuildRejected | BridgeRejectionCauseModelUnresolvable | BridgeRejectionCauseAuthBindingUnresolvable | BridgeRejectionCauseMcpCommandMissing | Literal['realm_backend_unavailable'] | BridgeRejectionCauseEnvKeyMissing | BridgeRejectionCauseHostEngineVersionChanged | BridgeRejectionCauseModelNotRealtime | BridgeRejectionCauseLiveAdapterUnavailable | Literal['live_transport_unavailable'] | Literal['live_channel_already_bound'] | Literal['live_channel_not_found'] | BridgeRejectionCauseLiveTransportUnsupported | Literal['resume_session_not_found'] | BridgeRejectionCauseCapabilityMissing | Literal['launch_mode_unsupported'] | Literal['launch_mode_placement_mismatch'] | BridgeRejectionCauseSessionOwnershipConflict | BridgeRejectionCauseForkInstructionRefused | BridgeRejectionCauseInstructionTargetRefused

# A typed reply from a member runtime (or mob host daemon) back to the
# supervisor, and — for `MemberOperatorReply` — from the controlling host
# back to a member's host.
#
# Not `PartialEq`/`Eq`: `MemberHistoryPage` carries `WireSessionMessage`
# rows and `MemberEventsPage` carries `AgentEvent` envelopes; both ride
# serialized-form equality adapters (`WireHistoryRow` / `WireEventRow`) so
# the reply chain keeps the `Eq` the comms envelope enums derive over it.
class BridgeReplyBindMember(TypedDict, total=False):
    address: Required[str]
    capabilities: Required[BridgeCapabilities]
    member_fence: Required[dict[str, Any]]
    peer_id: Required[str]
    result: Required[Literal['bind_member']]

class BridgeReplyAck(TypedDict, total=False):
    ok: Required[bool]
    result: Required[Literal['ack']]

class BridgeReplyObservation(TypedDict, total=False):
    accepting_inputs: NotRequired[Optional[bool]]
    current_run_id: NotRequired[Optional[str]]
    last_error: NotRequired[Optional[str]]
    observed_at: Required[str]
    peer_connectivity: NotRequired[Optional[BridgePeerConnectivity]]
    result: Required[Literal['observation']]
    state: Required[BridgeMemberRuntimeState]

class BridgeReplyDelivery(TypedDict, total=False):
    canonical_input_id: NotRequired[Optional[str]]
    input_id: Required[str]
    outcome: Required[BridgeDeliveryOutcome]
    result: Required[Literal['delivery']]

class BridgeReplyTrackedInputCancelled(TypedDict, total=False):
    expected_member: Required[BridgeMemberIncarnation]
    input_id: Required[str]
    outcome: Required[BridgeTrackedInputCancelOutcome]
    result: Required[Literal['tracked_input_cancelled']]

class BridgeReplyMemberRunStopped(TypedDict, total=False):
    expected_member: Required[BridgeMemberIncarnation]
    operation_id: Required[OperationId]
    receipt: Required[WireRunStopReceipt]
    result: Required[Literal['member_run_stopped']]

class BridgeReplyRunStartsHeld(TypedDict, total=False):
    result: Required[Literal['run_starts_held']]
    run: Required[dict[str, Literal['no_run']] | dict[str, Any]]

class BridgeReplyRetire(TypedDict, total=False):
    outcome: Required[dict[str, Any]]
    result: Required[Literal['retire']]

class BridgeReplyDestroy(TypedDict, total=False):
    inputs_abandoned: Required[int]
    result: Required[Literal['destroy']]

class BridgeReplySupervisorRotationFound(TypedDict, total=False):
    result: Required[Literal['supervisor_rotation']]
    outcome: Required[Literal['found']]
    state: Required[dict[str, Any]]

class BridgeReplySupervisorRotationNotFound(TypedDict, total=False):
    result: Required[Literal['supervisor_rotation']]
    operation_id: Required[str]
    outcome: Required[Literal['not_found']]

class BridgeReplyRejected(TypedDict, total=False):
    cause: Required[BridgeRejectionCause]
    reason: Required[str]
    result: Required[Literal['rejected']]

class BridgeReplyBindHost(TypedDict, total=False):
    address: Required[str]
    binding_generation: Required[int]
    capabilities: Required[BridgeCapabilities]
    host_peer_id: Required[str]
    live_endpoint: NotRequired[Optional[str]]
    result: Required[Literal['bind_host']]

class BridgeReplyHostRebound(TypedDict, total=False):
    binding_generation: Required[int]
    capabilities: Required[BridgeCapabilities]
    host_peer_id: Required[str]
    live_endpoint: NotRequired[Optional[str]]
    result: Required[Literal['host_rebound']]

class BridgeReplyHostRevoked(TypedDict, total=False):
    binding_generation: Required[int]
    epoch: Required[int]
    host_peer_id: Required[str]
    mob_id: Required[str]
    released_members: Required[list[str]]
    result: Required[Literal['host_revoked']]

class BridgeReplyMemberHistoryPage(TypedDict, total=False):
    generation: Required[int]
    page: Required[WireMemberHistoryPageBody]
    result: Required[Literal['member_history_page']]

class BridgeReplyMemberEventsPage(TypedDict, total=False):
    events: Required[list[dict[str, Any]]]
    fence_token: Required[int]
    from_seq: Required[int]
    generation: Required[int]
    next_seq: Required[int]
    outcomes_complete: Required[bool]
    result: Required[Literal['member_events_page']]
    runtime_incarnation: Required[str]
    turn_outcomes: NotRequired[list[BridgeTurnOutcomeRecord]]
    watermark: Required[int]

class BridgeReplyMemberMaterialized(TypedDict, total=False):
    adopted_first_turn: NotRequired[Optional[Literal['owed', 'started']]]
    advertised_address: Required[str]
    engine_version: Required[str]
    launch_outcome: Required[Literal['fresh', 'resumed_live', 'resumed_from_snapshot']]
    member_peer_id: Required[str]
    member_pubkey: Required[str]
    resolved_auth_binding: NotRequired[Optional[WireAuthBindingRef]]
    result: Required[Literal['member_materialized']]
    session_id: Required[str]
    spec_digest: Required[str]

class BridgeReplyMemberReleased(TypedDict, total=False):
    disposal: Required[dict[str, Any]]
    result: Required[Literal['member_released']]

class BridgeReplyHostStatus(TypedDict, total=False):
    capabilities: Required[BridgeCapabilities]
    members: Required[list[dict[str, Any]]]
    result: Required[Literal['host_status']]
    runtime_incarnation: Required[str]

class BridgeReplyHostBindingDescriptorIssued(TypedDict, total=False):
    delegated_bootstrap_proof: Required[str]
    descriptor: Required[WireHostBindingDescriptor]
    result: Required[Literal['host_binding_descriptor_issued']]
    target_supervisor: Required[BridgePeerSpec]

class BridgeReplyMemberLiveChannelOpened(TypedDict, total=False):
    open: Required[LiveOpenResult]
    result: Required[Literal['member_live_channel_opened']]

class BridgeReplyMemberLiveChannelClosed(TypedDict, total=False):
    result: Required[Literal['member_live_channel_closed']]
    status: Required[LiveCloseStatus]

class BridgeReplyMemberLiveChannelStatusReport(TypedDict, total=False):
    channel_id: Required[str]
    result: Required[Literal['member_live_channel_status_report']]
    status: Required[WireLiveAdapterStatus]

class BridgeReplyMemberLiveChannelControlled(TypedDict, total=False):
    outcome: Required[BridgeLiveControlOutcome]
    result: Required[Literal['member_live_channel_controlled']]

class BridgeReplyMemberOperatorReply(TypedDict, total=False):
    outcome: Required[dict[str, Any]]
    request_id: Required[str]
    result: Required[Literal['member_operator_reply']]

class BridgeReplyForkedParticipantCreated(TypedDict, total=False):
    capability: Required[dict[str, Any]]
    result: Required[Literal['forked_participant_created']]

class BridgeReplyForkedParticipantRevoked(TypedDict, total=False):
    outcome: Required[dict[str, Any] | dict[str, Literal['pending_attached_release']] | dict[str, Literal['converged']]]
    result: Required[Literal['forked_participant_revoked']]

class BridgeReplyHostFeatures(TypedDict, total=False):
    features: NotRequired[list[str]]
    result: Required[Literal['host_features']]

class BridgeReplyMemberVisibleTools(TypedDict, total=False):
    names: NotRequired[Optional[list[str]]]
    result: Required[Literal['member_visible_tools']]

class BridgeReplyMemberInstructionTargetRecorded(TypedDict, total=False):
    disposition: Required[Literal['recorded', 'already_recorded']]
    result: Required[Literal['member_instruction_target_recorded']]
    target_generation: Required[int]

class BridgeReplyMemberInstructionTargetReleased(TypedDict, total=False):
    disposition: NotRequired[Optional[Literal['released', 'already_unowned']]]
    result: Required[Literal['member_instruction_target_released']]

class BridgeReplyMemberQuiesced(TypedDict, total=False):
    agent_identity: Required[str]
    generation: Required[int]
    outcome: Required[dict[str, Any]]
    result: Required[Literal['member_quiesced']]

BridgeReply = BridgeReplyBindMember | BridgeReplyAck | BridgeReplyObservation | BridgeReplyDelivery | BridgeReplyTrackedInputCancelled | BridgeReplyMemberRunStopped | BridgeReplyRunStartsHeld | BridgeReplyRetire | BridgeReplyDestroy | BridgeReplySupervisorRotationFound | BridgeReplySupervisorRotationNotFound | BridgeReplyRejected | BridgeReplyBindHost | BridgeReplyHostRebound | BridgeReplyHostRevoked | BridgeReplyMemberHistoryPage | BridgeReplyMemberEventsPage | BridgeReplyMemberMaterialized | BridgeReplyMemberReleased | BridgeReplyHostStatus | BridgeReplyHostBindingDescriptorIssued | BridgeReplyMemberLiveChannelOpened | BridgeReplyMemberLiveChannelClosed | BridgeReplyMemberLiveChannelStatusReport | BridgeReplyMemberLiveChannelControlled | BridgeReplyMemberOperatorReply | BridgeReplyForkedParticipantCreated | BridgeReplyForkedParticipantRevoked | BridgeReplyHostFeatures | BridgeReplyMemberVisibleTools | BridgeReplyMemberInstructionTargetRecorded | BridgeReplyMemberInstructionTargetReleased | BridgeReplyMemberQuiesced

# Input content that can be either a plain text string or multimodal content blocks.
#
# Deserializes from either `"text"` or `[{type: "text", text: "..."}, ...]`.
# Provides `From<String>` and `From<&str>` for ergonomic construction.
ContentInput = str | list[ContentBlock]

# Request payload for `comms/send`.
class CommsSendParamsInput(TypedDict, total=False):
    allow_self_session: NotRequired[Optional[bool]]
    blocks: NotRequired[Optional[list[ContentBlock]]]
    body: Required[str]
    handling_mode: NotRequired[Optional[HandlingMode]]
    kind: Required[Literal['input']]
    session_id: Required[str]
    source: NotRequired[Optional[Literal['tcp', 'uds', 'stdin', 'webhook', 'rpc']]]
    stream: NotRequired[Optional[Literal['none', 'reserve_interaction']]]

class CommsSendParamsPeerMessage(TypedDict, total=False):
    blocks: NotRequired[Optional[list[ContentBlock]]]
    body: Required[str]
    content_taint: NotRequired[Optional[SendTaintOverride]]
    handling_mode: NotRequired[Optional[HandlingMode]]
    kind: Required[Literal['peer_message']]
    session_id: Required[str]
    to: Required[PeerId]

class CommsSendParamsPeerLifecycle(TypedDict, total=False):
    kind: Required[Literal['peer_lifecycle']]
    lifecycle_kind: Required[Literal['mob.peer_added', 'mob.peer_retired', 'mob.peer_unwired'] | Literal['mob.dismiss'] | Literal['mob.kickoff_pending'] | Literal['mob.kickoff_starting'] | Literal['mob.kickoff_started'] | Literal['mob.kickoff_callback_pending'] | Literal['mob.kickoff_failed'] | Literal['mob.kickoff_cancelled']]
    params: Required[CommsPeerLifecycleParams]
    session_id: Required[str]
    to: Required[PeerId]

class CommsSendParamsPeerRequest(TypedDict, total=False):
    blocks: NotRequired[Optional[list[ContentBlock]]]
    content_taint: NotRequired[Optional[SendTaintOverride]]
    handling_mode: NotRequired[Optional[HandlingMode]]
    intent: Required[CommsPeerRequestIntent]
    kind: Required[Literal['peer_request']]
    params: Required[CommsPeerRequestParams]
    session_id: Required[str]
    stream: NotRequired[Optional[Literal['none', 'reserve_interaction']]]
    to: Required[PeerId]

class CommsSendParamsPeerResponse(TypedDict, total=False):
    blocks: NotRequired[Optional[list[ContentBlock]]]
    content_taint: NotRequired[Optional[SendTaintOverride]]
    handling_mode: NotRequired[Optional[HandlingMode]]
    in_reply_to: Required[InteractionId]
    kind: Required[Literal['peer_response']]
    result: NotRequired[Optional[CommsPeerResponseResult]]
    session_id: Required[str]
    status: Required[Literal['accepted', 'completed', 'failed']]
    to: Required[PeerId]

CommsSendParams = CommsSendParamsInput | CommsSendParamsPeerMessage | CommsSendParamsPeerLifecycle | CommsSendParamsPeerRequest | CommsSendParamsPeerResponse

# Comms/session-stream RPC contract for PeerIngressTerminalOutcomeKind.
PeerIngressTerminalOutcomeKind = Literal['accepted', 'deduplicated', 'rejected']

# Strongest successful peer-delivery fact proved by the selected transport.
class PeerDeliveryOutcomeDurablyResolvedPayload(TypedDict, total=False):
    outcome: Required[PeerIngressTerminalOutcomeKind]

class PeerDeliveryOutcomeDurablyResolved(TypedDict, total=False):
    durably_resolved: Required[PeerDeliveryOutcomeDurablyResolvedPayload]

PeerDeliveryOutcome = PeerDeliveryOutcomeDurablyResolved | Literal['acked'] | Literal['volatile_handed_off'] | Literal['queued']

# Response payload for `comms/send`.
class CommsSendResultInputAccepted(TypedDict, total=False):
    interaction_id: Required[str]
    kind: Required[Literal['input_accepted']]
    stream_reserved: Required[bool]

class CommsSendResultPeerMessageSent(TypedDict, total=False):
    delivery: Required[PeerDeliveryOutcome]
    envelope_id: Required[str]
    kind: Required[Literal['peer_message_sent']]

class CommsSendResultPeerLifecycleSent(TypedDict, total=False):
    delivery: Required[PeerDeliveryOutcome]
    envelope_id: Required[str]
    kind: Required[Literal['peer_lifecycle_sent']]

class CommsSendResultPeerRequestSent(TypedDict, total=False):
    delivery: Required[PeerDeliveryOutcome]
    envelope_id: Required[str]
    interaction_id: Required[str]
    kind: Required[Literal['peer_request_sent']]
    request_id: Required[str]
    stream_reserved: Required[bool]

class CommsSendResultPeerResponseSent(TypedDict, total=False):
    delivery: Required[PeerDeliveryOutcome]
    envelope_id: Required[str]
    in_reply_to: Required[str]
    kind: Required[Literal['peer_response_sent']]

CommsSendResult = CommsSendResultInputAccepted | CommsSendResultPeerMessageSent | CommsSendResultPeerLifecycleSent | CommsSendResultPeerRequestSent | CommsSendResultPeerResponseSent

# Why a peer was unreachable for a `comms/send` dispatch.
CommsPeerUnreachableReason = Literal['offline_or_no_ack', 'transport_error']

# Typed reason a peer rejected our envelope at its ingress admission gate.
#
# This mirrors `meerkat_comms::DropReason` across the core boundary so
# `SendError::AdmissionDropped` can carry the typed cause all the way to
# REST/RPC/MCP error payloads. Callers distinguish transport-level failure
# (`PeerOffline`) from policy-level rejection (`AdmissionDropped { reason }`)
# without collapsing both into "peer unreachable".
AdmissionDropReason = Literal['untrusted_sender', 'classification_rejected', 'session_closed', 'inbox_full']

# The caller's next safe move after an ambiguous `comms/send`.
CommsSendRequiredAction = Literal['reconcile']

# Why a durable session refuses to serve a resume while its content stays
# intact on disk. Typed companion of
# [`SessionError::DurableTailHeldForRecovery`],
# [`SessionError::DurableTailRecoveryRefused`], and
# [`SessionError::DurableEvidenceQuarantined`] so surfaces route "held,
# nothing lost" separately from "the service faulted" without parsing prose.
DurableResumeHold = Literal['tail_held_for_recovery', 'recovery_refused', 'evidence_quarantined', 'audited_endpoint_divergence']

# Why a peer message to a seated member that is not materialized in its
# process was not delivered: the member's mob refused, or could not finish,
# the wake the message needed.
#
# Every refusal means "not delivered": the envelope was never handed to the
# recipient's inbox, so a retry cannot duplicate it. Only a peer that is not
# a member at all is `peer not found`; a seated member is never reported
# that way, whatever its residency.
#
# Closed vocabulary: a new refusal is a breaking change for every SDK that
# parses it.
class PeerWakeRefusalMemberBroken(TypedDict, total=False):
    hold: NotRequired[Optional[DurableResumeHold]]
    kind: Required[Literal['member_broken']]
    reason: Required[str]

class PeerWakeRefusalMemberRetiring(TypedDict, total=False):
    kind: Required[Literal['member_retiring']]

class PeerWakeRefusalMobNotRunning(TypedDict, total=False):
    kind: Required[Literal['mob_not_running']]

class PeerWakeRefusalAdmissionClosed(TypedDict, total=False):
    kind: Required[Literal['admission_closed']]

class PeerWakeRefusalWakeTimedOut(TypedDict, total=False):
    kind: Required[Literal['wake_timed_out']]

class PeerWakeRefusalMobUnavailable(TypedDict, total=False):
    kind: Required[Literal['mob_unavailable']]

class PeerWakeRefusalMaterializationLost(TypedDict, total=False):
    kind: Required[Literal['materialization_lost']]

class PeerWakeRefusalNonAuthoritativeComposition(TypedDict, total=False):
    kind: Required[Literal['non_authoritative_composition']]

class PeerWakeRefusalHostPreparationPending(TypedDict, total=False):
    kind: Required[Literal['host_preparation_pending']]

class PeerWakeRefusalResumeGateUnavailable(TypedDict, total=False):
    kind: Required[Literal['resume_gate_unavailable']]

class PeerWakeRefusalHostOwned(TypedDict, total=False):
    kind: Required[Literal['host_owned']]

class PeerWakeRefusalLifecycleOriginFenced(TypedDict, total=False):
    kind: Required[Literal['lifecycle_origin_fenced']]

class PeerWakeRefusalSenderWaking(TypedDict, total=False):
    kind: Required[Literal['sender_waking']]

PeerWakeRefusal = PeerWakeRefusalMemberBroken | PeerWakeRefusalMemberRetiring | PeerWakeRefusalMobNotRunning | PeerWakeRefusalAdmissionClosed | PeerWakeRefusalWakeTimedOut | PeerWakeRefusalMobUnavailable | PeerWakeRefusalMaterializationLost | PeerWakeRefusalNonAuthoritativeComposition | PeerWakeRefusalHostPreparationPending | PeerWakeRefusalResumeGateUnavailable | PeerWakeRefusalHostOwned | PeerWakeRefusalLifecycleOriginFenced | PeerWakeRefusalSenderWaking

# Typed error data for `comms/send` failures.
#
# The error taxonomy is owned here (K17): surfaces serialize this contract
# as JSON-RPC `error.data` instead of hand-shaping per-surface payloads.
class CommsSendErrorDataPeerNotFoundOrNotTrusted(TypedDict, total=False):
    code: Required[Literal['peer_not_found_or_not_trusted']]
    message: Required[str]
    peer: Required[str]

class CommsSendErrorDataPeerUnreachable(TypedDict, total=False):
    code: Required[Literal['peer_unreachable']]
    details: NotRequired[Optional[str]]
    message: Required[str]
    peer: Required[str]
    reason: Required[CommsPeerUnreachableReason]

class CommsSendErrorDataPeerAdmissionDropped(TypedDict, total=False):
    code: Required[Literal['peer_admission_dropped']]
    message: Required[str]
    peer: Required[str]
    reason: Required[AdmissionDropReason]

class CommsSendErrorDataPeerInputRejected(TypedDict, total=False):
    code: Required[Literal['peer_input_rejected']]
    envelope_id: Required[str]
    message: Required[str]
    peer: Required[str]

class CommsSendErrorDataSendAmbiguous(TypedDict, total=False):
    code: Required[Literal['send_ambiguous']]
    envelope_id: Required[str]
    message: Required[str]
    required_action: Required[CommsSendRequiredAction]
    retry_safe: Required[bool]

class CommsSendErrorDataSendFailed(TypedDict, total=False):
    code: Required[Literal['send_failed']]
    message: Required[str]

class CommsSendErrorDataInvalidCommand(TypedDict, total=False):
    code: Required[Literal['invalid_command']]
    message: Required[str]

class CommsSendErrorDataPeerWakeRefused(TypedDict, total=False):
    code: Required[Literal['peer_wake_refused']]
    envelope_id: Required[str]
    message: Required[str]
    peer: Required[str]
    refusal: Required[PeerWakeRefusal]
    retryable: Required[bool]

CommsSendErrorData = CommsSendErrorDataPeerNotFoundOrNotTrusted | CommsSendErrorDataPeerUnreachable | CommsSendErrorDataPeerAdmissionDropped | CommsSendErrorDataPeerInputRejected | CommsSendErrorDataSendAmbiguous | CommsSendErrorDataSendFailed | CommsSendErrorDataInvalidCommand | CommsSendErrorDataPeerWakeRefused

# Closed discriminator carried in [`CommsChecksumTokenResult`].
CommsChecksumTokenResultIntent = Literal['checksum_token']

# Closed request-intent vocabulary for [`CommsCommandRequest::PeerRequest`].
#
# This is the canonical, core-owned set of intents a public `peer_request`
# command may carry. Unknown strings fail at the serde deserialization
# boundary and cannot fall through to a local match or string default — the
# closed set is enforced structurally, not by a runtime string comparison.
#
# The domain envelope [`CommsCommand::PeerRequest`] intentionally keeps a wider
# open intent space (it also carries mob topology intents such as
# `mob.peer_added`); this enum is the narrow vocabulary admitted at the public
# request surface. Surfaces that accept the public comms contract re-import
# this type so they share the same fail-closed guarantee.
CommsPeerRequestIntent = Literal['supervisor.bridge', 'checksum_token']

# Typed params for public `peer_request`.
CommsPeerRequestParams = BridgeCommand | CommsChecksumTokenParams

# Typed result payload for public `peer_response`.
#
# Compatibility JSON is intentionally not accepted here. Callers that include
# a `result` field must provide a typed bridge reply shape.
CommsPeerResponseResult = BridgeReply | CommsChecksumTokenResult

# Handling mode for ordinary content-bearing work.
#
# `Queue` means outer-loop / next-turn handling and leaves the current run
# untouched.
# `Steer` means inner-loop handling and requests injection at the earliest
# admissible cooperative boundary, while remaining ordinary work rather than
# an out-of-band control-plane command.
HandlingMode = Literal['queue', 'steer']

# Display-only slug for a peer.
#
# `PeerName` is **not** a routing key after Wave-B V5: the router resolves
# sends by [`PeerId`], and trust stores are keyed by [`PeerId`]. `PeerName`
# is retained so human-facing surfaces (CLI, REST `comms.peers`, logs) can
# render a recognisable handle next to the opaque id.
PeerName = str

# Typed transport atom for a peer address.
#
# Replaces the old free-form `address: String` on `PeerDirectoryEntry` so
# callers cannot accidentally invent new transports by string concatenation
# at a call site.
PeerTransport = Literal['inproc', 'uds', 'tcp']

# Comms/session-stream RPC contract for PeerDirectorySource.
PeerDirectorySource = Literal['trusted', 'inproc', 'trusted_and_inproc', 'unknown']

# Comms/session-stream RPC contract for PeerSendability.
PeerSendability = Literal['peer_message', 'peer_request', 'peer_response']

# Per-send tri-state override for the outbound content-taint declaration.
#
# Carried as `Option<SendTaintOverride>` on the comms send surfaces: an
# ABSENT override (`None`) inherits the runtime-level declaration installed
# via `set_outbound_content_taint`; `Undeclared` strips the declaration for
# this send (the envelope carries no taint field); `Declare(taint)` stamps
# exactly `taint`. Inherit, disable, and set are three different facts — a
# two-state override would collapse them.
SendTaintOverride = dict[str, SenderContentTaint] | Literal['undeclared']

# Unique identifier for a session (UUID v7 for time-ordering)
SessionId = str

# Opaque identity of one live channel binding.
#
# A replacement channel receives a new value. Semantic observations retain
# this identity so a delayed callback from the old binding fails its fence.
LiveChannelId = str

@dataclass
class LiveContextObservationId:
    """Opaque provenance identifier. Its namespace is data, not admission or
temporal authority; only the runtime's generated registry grants a claim."""
    channel_id: LiveChannelId
    namespace: str
    nonce: str


@dataclass
class RealtimeMessageOrigin:
    """Realtime provenance of a transcript row the realtime materializer committed."""
    canonical_row_sequence: int
    channel_id: LiveChannelId
    session_id: SessionId
    context_observation_id: Optional[LiveContextObservationId] = None
    provider_item_ids: Optional[list[str]] = None


# Canonical transcript message for public wire surfaces.
#
# Not `PartialEq`: the `BlockAssistant.blocks` variant carries
# `WireAssistantBlock`s which hold opaque tool-call args as
# `Box<RawValue>`. See `WireAssistantBlock` doc.
class WireSessionMessageSystem(TypedDict, total=False):
    content: Required[str]
    created_at: Required[str]
    identity: NotRequired[Optional[dict[str, Any]]]
    instruction_activation: NotRequired[Optional[InstructionActivationIdentity]]
    instruction_entry: NotRequired[Optional[dict[str, Any] | Any]]
    prompt_version: NotRequired[Optional[SystemPromptVersionIdentity]]
    retired_instruction_body: NotRequired[Optional[dict[str, Any] | Any]]
    role: Required[Literal['system']]

class WireSessionMessageSystemNotice(TypedDict, total=False):
    blocks: NotRequired[list[SystemNoticeBlock]]
    body: NotRequired[Optional[str]]
    created_at: Required[str]
    kind: Required[SystemNoticeKind]
    role: Required[Literal['system_notice']]
    runtime_origin: NotRequired[Optional[dict[str, Any]]]

class WireSessionMessageUser(TypedDict, total=False):
    content: Required[WireContentInput]
    created_at: Required[str]
    interaction_id: NotRequired[Optional[InteractionId]]
    role: Required[Literal['user']]
    run_id: NotRequired[Optional[RunId]]
    transcript_role: NotRequired[TranscriptUserRole]

class WireSessionMessageBlockAssistant(TypedDict, total=False):
    assistant_message_id: NotRequired[Optional[AssistantMessageId]]
    blocks: Required[list[WireAssistantBlock]]
    created_at: Required[str]
    interaction_id: NotRequired[Optional[InteractionId]]
    realtime_origin: NotRequired[Optional[RealtimeMessageOrigin]]
    role: Required[Literal['block_assistant']]
    run_id: NotRequired[Optional[RunId]]
    stop_reason: NotRequired[Optional[WireStopReason]]

class WireSessionMessageToolResults(TypedDict, total=False):
    created_at: Required[str]
    results: Required[list[WireToolResult]]
    role: Required[Literal['tool_results']]

WireSessionMessage = WireSessionMessageSystem | WireSessionMessageSystemNotice | WireSessionMessageUser | WireSessionMessageBlockAssistant | WireSessionMessageToolResults

# Equality adapter over a canonical wire transcript row.
#
# `WireSessionMessage` deliberately derives no `PartialEq` (opaque
# tool-call args ride `RawValue`), but the bridge reply chain that
# carries history pages must be `Eq` (the comms envelope enums derive
# it). Equality here is semantic-JSON equality of the serialized wire
# form — exactly the fact reply comparison needs. Transparent: the wire
# shape stays the raw row object.
WireHistoryRow = WireSessionMessage


def parse_work_completion_policy(value: Any) -> "WorkCompletionPolicy":
    """Fail-closed wire parser for WorkCompletionPolicy (K21)."""
    data = _expect_wire_object(value, 'WorkCompletionPolicy')
    tag = _expect_wire_str(_require_wire_field(data, 'kind', 'WorkCompletionPolicy'), 'WorkCompletionPolicy.kind')
    if tag == 'self_attest':
        parsed_self_attest: dict[str, Any] = {'kind': 'self_attest'}
        return parsed_self_attest
    if tag == 'host_confirmed':
        parsed_host_confirmed: dict[str, Any] = {'kind': 'host_confirmed'}
        return parsed_host_confirmed
    if tag == 'principal_confirmed':
        parsed_principal_confirmed: dict[str, Any] = {'kind': 'principal_confirmed'}
        return parsed_principal_confirmed
    if tag == 'supervisor':
        parsed_supervisor: dict[str, Any] = {'kind': 'supervisor'}
        parsed_supervisor['owner_key'] = WorkOwnerKey.from_wire(_require_wire_field(data, 'owner_key', 'WorkCompletionPolicy'))
        return parsed_supervisor
    if tag == 'reviewer_quorum':
        parsed_reviewer_quorum: dict[str, Any] = {'kind': 'reviewer_quorum'}
        parsed_reviewer_quorum['threshold'] = _expect_wire_int(_require_wire_field(data, 'threshold', 'WorkCompletionPolicy'), 'WorkCompletionPolicy.reviewer_quorum.threshold')
        return parsed_reviewer_quorum
    raise _wire_parse_error('WorkCompletionPolicy', f"unknown `kind` value `{tag}`")


def parse_work_edge_kind(value: Any) -> "WorkEdgeKind":
    """Fail-closed wire parser for WorkEdgeKind (K21)."""
    return _expect_wire_enum(value, ('blocks', 'parent', 'related', 'supersedes', 'derived_from',), 'WorkEdgeKind')


def parse_work_graph_event_kind(value: Any) -> "WorkGraphEventKind":
    """Fail-closed wire parser for WorkGraphEventKind (K21)."""
    return _expect_wire_enum(value, ('created', 'updated', 'readiness_observed', 'claimed', 'released', 'blocked', 'unblocked', 'closed', 'linked', 'evidence_added', 'attention_created', 'attention_updated', 'execution_bound', 'execution_transitioned',), 'WorkGraphEventKind')


def parse_attention_continuity_view(value: Any) -> "AttentionContinuityView":
    """Wire parser for AttentionContinuityView (K21): a variant this SDK knows is parsed
    fail-closed; an object whose `continuity` it does not know is kept as it came.
    """
    data = _expect_wire_object(value, 'AttentionContinuityView')
    tag = _expect_wire_str(_require_wire_field(data, 'continuity', 'AttentionContinuityView'), 'AttentionContinuityView.continuity')
    if tag == 'no_head':
        parsed_no_head: dict[str, Any] = {'continuity': 'no_head'}
        return parsed_no_head
    if tag == 'read':
        parsed_read: dict[str, Any] = {'continuity': 'read'}
        parsed_read['enrolled'] = _expect_wire_bool(_require_wire_field(data, 'enrolled', 'AttentionContinuityView'), 'AttentionContinuityView.read.enrolled')
        parsed_read['ledger_epoch'] = _expect_wire_int(_require_wire_field(data, 'ledger_epoch', 'AttentionContinuityView'), 'AttentionContinuityView.read.ledger_epoch')
        parsed_read['ledger_resolutions'] = _expect_wire_int(_require_wire_field(data, 'ledger_resolutions', 'AttentionContinuityView'), 'AttentionContinuityView.read.ledger_resolutions')
        parsed_read['ledger_starts'] = _expect_wire_int(_require_wire_field(data, 'ledger_starts', 'AttentionContinuityView'), 'AttentionContinuityView.read.ledger_starts')
        parsed_read['verdict'] = _expect_wire_str(_require_wire_field(data, 'verdict', 'AttentionContinuityView'), 'AttentionContinuityView.read.verdict')
        parsed_read['witness'] = parse_attention_witness_view(_require_wire_field(data, 'witness', 'AttentionContinuityView'))
        return parsed_read
    if tag == 'unanswered':
        parsed_unanswered: dict[str, Any] = {'continuity': 'unanswered'}
        return parsed_unanswered
    # A `continuity` this SDK does not know: kept as it came.
    return dict(data)


def parse_attention_start_pass(value: Any) -> "AttentionStartPass":
    """Wire parser for AttentionStartPass (K21): a variant this SDK knows is parsed
    fail-closed; an object whose `pass` it does not know is kept as it came.
    """
    data = _expect_wire_object(value, 'AttentionStartPass')
    tag = _expect_wire_str(_require_wire_field(data, 'pass', 'AttentionStartPass'), 'AttentionStartPass.pass')
    if tag == 'not_run':
        parsed_not_run: dict[str, Any] = {'pass': 'not_run'}
        parsed_not_run['reason'] = _expect_wire_str(_require_wire_field(data, 'reason', 'AttentionStartPass'), 'AttentionStartPass.not_run.reason')
        return parsed_not_run
    if tag == 'in_progress':
        parsed_in_progress: dict[str, Any] = {'pass': 'in_progress'}
        parsed_in_progress['pass_id'] = _expect_wire_str(_require_wire_field(data, 'pass_id', 'AttentionStartPass'), 'AttentionStartPass.in_progress.pass_id')
        parsed_in_progress['started_at'] = _expect_wire_str(_require_wire_field(data, 'started_at', 'AttentionStartPass'), 'AttentionStartPass.in_progress.started_at')
        return parsed_in_progress
    if tag == 'complete':
        parsed_complete: dict[str, Any] = {'pass': 'complete'}
        parsed_complete['decision'] = parse_attention_start_pass_decision(_require_wire_field(data, 'decision', 'AttentionStartPass'))
        parsed_complete['ended_at'] = _expect_wire_str(_require_wire_field(data, 'ended_at', 'AttentionStartPass'), 'AttentionStartPass.complete.ended_at')
        parsed_complete['pass_id'] = _expect_wire_str(_require_wire_field(data, 'pass_id', 'AttentionStartPass'), 'AttentionStartPass.complete.pass_id')
        parsed_complete['started_at'] = _expect_wire_str(_require_wire_field(data, 'started_at', 'AttentionStartPass'), 'AttentionStartPass.complete.started_at')
        return parsed_complete
    if tag == 'unanswered':
        parsed_unanswered: dict[str, Any] = {'pass': 'unanswered'}
        return parsed_unanswered
    # A `pass` this SDK does not know: kept as it came.
    return dict(data)


def parse_attention_weighing_view(value: Any) -> "AttentionWeighingView":
    """Wire parser for AttentionWeighingView (K21): a variant this SDK knows is parsed
    fail-closed; an object whose `ledger` it does not know is kept as it came.
    """
    data = _expect_wire_object(value, 'AttentionWeighingView')
    tag = _expect_wire_str(_require_wire_field(data, 'ledger', 'AttentionWeighingView'), 'AttentionWeighingView.ledger')
    if tag == 'no_ledger':
        parsed_no_ledger: dict[str, Any] = {'ledger': 'no_ledger'}
        return parsed_no_ledger
    if tag == 'unknown_ledger_version':
        parsed_unknown_ledger_version: dict[str, Any] = {'ledger': 'unknown_ledger_version'}
        parsed_unknown_ledger_version['version'] = _expect_wire_int(_require_wire_field(data, 'version', 'AttentionWeighingView'), 'AttentionWeighingView.unknown_ledger_version.version')
        return parsed_unknown_ledger_version
    if tag == 'earlier_ledger_version':
        parsed_earlier_ledger_version: dict[str, Any] = {'ledger': 'earlier_ledger_version'}
        parsed_earlier_ledger_version['version'] = _expect_wire_int(_require_wire_field(data, 'version', 'AttentionWeighingView'), 'AttentionWeighingView.earlier_ledger_version.version')
        return parsed_earlier_ledger_version
    if tag == 'unreadable_ledger':
        parsed_unreadable_ledger: dict[str, Any] = {'ledger': 'unreadable_ledger'}
        return parsed_unreadable_ledger
    if tag == 'no_row':
        parsed_no_row: dict[str, Any] = {'ledger': 'no_row'}
        return parsed_no_row
    if tag == 'unreadable_row':
        parsed_unreadable_row: dict[str, Any] = {'ledger': 'unreadable_row'}
        return parsed_unreadable_row
    if tag == 'row':
        parsed_row: dict[str, Any] = {'ledger': 'row'}
        parsed_row['evidence'] = _expect_wire_str(_require_wire_field(data, 'evidence', 'AttentionWeighingView'), 'AttentionWeighingView.row.evidence')
        parsed_row['incomplete_end_starts'] = _expect_wire_int(_require_wire_field(data, 'incomplete_end_starts', 'AttentionWeighingView'), 'AttentionWeighingView.row.incomplete_end_starts')
        parsed_row['item_revision'] = _expect_wire_int(_require_wire_field(data, 'item_revision', 'AttentionWeighingView'), 'AttentionWeighingView.row.item_revision')
        parsed_row['marked_by'] = parse_attention_marked_by_view(_require_wire_field(data, 'marked_by', 'AttentionWeighingView'))
        parsed_row['marked_item_revision'] = _expect_wire_int(_require_wire_field(data, 'marked_item_revision', 'AttentionWeighingView'), 'AttentionWeighingView.row.marked_item_revision')
        parsed_row['reconciliations'] = [AttentionReconciliationView.from_wire(_item) for _item in _expect_wire_list(_require_wire_field(data, 'reconciliations', 'AttentionWeighingView'), 'AttentionWeighingView.row.reconciliations')]
        parsed_row['record'] = _expect_wire_str(_require_wire_field(data, 'record', 'AttentionWeighingView'), 'AttentionWeighingView.row.record')
        parsed_row['row_revision'] = _expect_wire_int(_require_wire_field(data, 'row_revision', 'AttentionWeighingView'), 'AttentionWeighingView.row.row_revision')
        parsed_row['started_claimed_at_utc_ms'] = _expect_wire_int(_require_wire_field(data, 'started_claimed_at_utc_ms', 'AttentionWeighingView'), 'AttentionWeighingView.row.started_claimed_at_utc_ms')
        parsed_row['started_over_item_revision'] = _expect_wire_int(_require_wire_field(data, 'started_over_item_revision', 'AttentionWeighingView'), 'AttentionWeighingView.row.started_over_item_revision')
        parsed_row['started_over_record'] = _expect_wire_str(_require_wire_field(data, 'started_over_record', 'AttentionWeighingView'), 'AttentionWeighingView.row.started_over_record')
        parsed_row['starts'] = _expect_wire_int(_require_wire_field(data, 'starts', 'AttentionWeighingView'), 'AttentionWeighingView.row.starts')
        parsed_row['verdict'] = _expect_wire_str(_require_wire_field(data, 'verdict', 'AttentionWeighingView'), 'AttentionWeighingView.row.verdict')
        return parsed_row
    if tag == 'unanswered':
        parsed_unanswered: dict[str, Any] = {'ledger': 'unanswered'}
        return parsed_unanswered
    # A `ledger` this SDK does not know: kept as it came.
    return dict(data)


def parse_work_evidence_kind(value: Any) -> "WorkEvidenceKind":
    """Fail-closed wire parser for WorkEvidenceKind (K21)."""
    return _expect_wire_enum(value, ('host_confirmation', 'principal_confirmation', 'supervisor_confirmation', 'reviewer_confirmation', 'self_attest',), 'WorkEvidenceKind')


def parse_attention_delegated_authority(value: Any) -> "AttentionDelegatedAuthority":
    """Fail-closed wire parser for AttentionDelegatedAuthority (K21)."""
    return _expect_wire_enum(value, ('add_evidence', 'close_own_review_item', 'request_closure', 'close_if_policy_allows',), 'AttentionDelegatedAuthority')


def parse_work_attention_mode(value: Any) -> "WorkAttentionMode":
    """Fail-closed wire parser for WorkAttentionMode (K21)."""
    return _expect_wire_enum(value, ('pursue', 'coordinate', 'review', 'falsify', 'judge', 'observe',), 'WorkAttentionMode')


def parse_work_attention_status(value: Any) -> "WorkAttentionStatus":
    """Fail-closed wire parser for WorkAttentionStatus (K21)."""
    data = _expect_wire_object(value, 'WorkAttentionStatus')
    tag = _expect_wire_str(_require_wire_field(data, 'state', 'WorkAttentionStatus'), 'WorkAttentionStatus.state')
    if tag == 'active':
        parsed_active: dict[str, Any] = {'state': 'active'}
        return parsed_active
    if tag == 'paused':
        parsed_paused: dict[str, Any] = {'state': 'paused'}
        if data.get('until') is not None:
            parsed_paused['until'] = _expect_wire_str(data['until'], 'WorkAttentionStatus.paused.until')
        return parsed_paused
    if tag == 'superseded':
        parsed_superseded: dict[str, Any] = {'state': 'superseded'}
        return parsed_superseded
    if tag == 'stopped':
        parsed_stopped: dict[str, Any] = {'state': 'stopped'}
        return parsed_stopped
    raise _wire_parse_error('WorkAttentionStatus', f"unknown `state` value `{tag}`")


def parse_work_attention_target(value: Any) -> "WorkAttentionTarget":
    """Fail-closed wire parser for WorkAttentionTarget (K21)."""
    data = _expect_wire_object(value, 'WorkAttentionTarget')
    tag = _expect_wire_str(_require_wire_field(data, 'kind', 'WorkAttentionTarget'), 'WorkAttentionTarget.kind')
    if tag == 'session':
        parsed_session: dict[str, Any] = {'kind': 'session'}
        parsed_session['session_id'] = _expect_wire_str(_require_wire_field(data, 'session_id', 'WorkAttentionTarget'), 'WorkAttentionTarget.session.session_id')
        return parsed_session
    if tag == 'lowered_owner':
        parsed_lowered_owner: dict[str, Any] = {'kind': 'lowered_owner'}
        parsed_lowered_owner['owner_key'] = WorkOwnerKey.from_wire(_require_wire_field(data, 'owner_key', 'WorkAttentionTarget'))
        return parsed_lowered_owner
    raise _wire_parse_error('WorkAttentionTarget', f"unknown `kind` value `{tag}`")


def parse_attention_witness_view(value: Any) -> "AttentionWitnessView":
    """Wire parser for AttentionWitnessView (K21): a variant this SDK knows is parsed
    fail-closed; an object whose `witness` it does not know is kept as it came.
    """
    data = _expect_wire_object(value, 'AttentionWitnessView')
    tag = _expect_wire_str(_require_wire_field(data, 'witness', 'AttentionWitnessView'), 'AttentionWitnessView.witness')
    if tag == 'not_held':
        parsed_not_held: dict[str, Any] = {'witness': 'not_held'}
        return parsed_not_held
    if tag == 'held':
        parsed_held: dict[str, Any] = {'witness': 'held'}
        parsed_held['epoch'] = _expect_wire_int(_require_wire_field(data, 'epoch', 'AttentionWitnessView'), 'AttentionWitnessView.held.epoch')
        parsed_held['names_ledger'] = _expect_wire_bool(_require_wire_field(data, 'names_ledger', 'AttentionWitnessView'), 'AttentionWitnessView.held.names_ledger')
        parsed_held['resolutions'] = _expect_wire_int(_require_wire_field(data, 'resolutions', 'AttentionWitnessView'), 'AttentionWitnessView.held.resolutions')
        parsed_held['starts'] = _expect_wire_int(_require_wire_field(data, 'starts', 'AttentionWitnessView'), 'AttentionWitnessView.held.starts')
        return parsed_held
    # A `witness` this SDK does not know: kept as it came.
    return dict(data)


def parse_attention_start_pass_decision(value: Any) -> "AttentionStartPassDecision":
    """Wire parser for AttentionStartPassDecision (K21): a variant this SDK knows is parsed
    fail-closed; an object whose `kind` it does not know is kept as it came.
    """
    data = _expect_wire_object(value, 'AttentionStartPassDecision')
    tag = _expect_wire_str(_require_wire_field(data, 'kind', 'AttentionStartPassDecision'), 'AttentionStartPassDecision.kind')
    if tag == 'not_asked':
        parsed_not_asked: dict[str, Any] = {'kind': 'not_asked'}
        return parsed_not_asked
    if tag == 'opted_out':
        parsed_opted_out: dict[str, Any] = {'kind': 'opted_out'}
        return parsed_opted_out
    if tag == 'handed_over':
        parsed_handed_over: dict[str, Any] = {'kind': 'handed_over'}
        parsed_handed_over['starts'] = _expect_wire_int(_require_wire_field(data, 'starts', 'AttentionStartPassDecision'), 'AttentionStartPassDecision.handed_over.starts')
        return parsed_handed_over
    if tag == 'hand_over_refused':
        parsed_hand_over_refused: dict[str, Any] = {'kind': 'hand_over_refused'}
        parsed_hand_over_refused['starts'] = _expect_wire_int(_require_wire_field(data, 'starts', 'AttentionStartPassDecision'), 'AttentionStartPassDecision.hand_over_refused.starts')
        parsed_hand_over_refused['withdrawn'] = _expect_wire_bool(_require_wire_field(data, 'withdrawn', 'AttentionStartPassDecision'), 'AttentionStartPassDecision.hand_over_refused.withdrawn')
        return parsed_hand_over_refused
    if tag == 'hand_over_failed':
        parsed_hand_over_failed: dict[str, Any] = {'kind': 'hand_over_failed'}
        parsed_hand_over_failed['starts'] = _expect_wire_int(_require_wire_field(data, 'starts', 'AttentionStartPassDecision'), 'AttentionStartPassDecision.hand_over_failed.starts')
        return parsed_hand_over_failed
    if tag == 'up_to_date':
        parsed_up_to_date: dict[str, Any] = {'kind': 'up_to_date'}
        return parsed_up_to_date
    if tag == 'already_started':
        parsed_already_started: dict[str, Any] = {'kind': 'already_started'}
        if data.get('starts') is not None:
            parsed_already_started['starts'] = _expect_wire_int(data['starts'], 'AttentionStartPassDecision.already_started.starts')
        return parsed_already_started
    if tag == 'claim_lost':
        parsed_claim_lost: dict[str, Any] = {'kind': 'claim_lost'}
        return parsed_claim_lost
    if tag == 'not_active':
        parsed_not_active: dict[str, Any] = {'kind': 'not_active'}
        return parsed_not_active
    if tag == 'no_record':
        parsed_no_record: dict[str, Any] = {'kind': 'no_record'}
        return parsed_no_record
    if tag == 'untrusted':
        parsed_untrusted: dict[str, Any] = {'kind': 'untrusted'}
        return parsed_untrusted
    if tag == 'unresolved':
        parsed_unresolved: dict[str, Any] = {'kind': 'unresolved'}
        return parsed_unresolved
    if tag == 'ended_incomplete':
        parsed_ended_incomplete: dict[str, Any] = {'kind': 'ended_incomplete'}
        return parsed_ended_incomplete
    if tag == 'offer_refused':
        parsed_offer_refused: dict[str, Any] = {'kind': 'offer_refused'}
        return parsed_offer_refused
    if tag == 'exchange_limit':
        parsed_exchange_limit: dict[str, Any] = {'kind': 'exchange_limit'}
        parsed_exchange_limit['limit'] = _expect_wire_int(_require_wire_field(data, 'limit', 'AttentionStartPassDecision'), 'AttentionStartPassDecision.exchange_limit.limit')
        parsed_exchange_limit['starts'] = _expect_wire_int(_require_wire_field(data, 'starts', 'AttentionStartPassDecision'), 'AttentionStartPassDecision.exchange_limit.starts')
        return parsed_exchange_limit
    if tag == 'continuity_not_carried':
        parsed_continuity_not_carried: dict[str, Any] = {'kind': 'continuity_not_carried'}
        return parsed_continuity_not_carried
    if tag == 'store_written_past_the_ledger':
        parsed_store_written_past_the_ledger: dict[str, Any] = {'kind': 'store_written_past_the_ledger'}
        return parsed_store_written_past_the_ledger
    if tag == 'no_ledger':
        parsed_no_ledger: dict[str, Any] = {'kind': 'no_ledger'}
        return parsed_no_ledger
    if tag == 'unknown_ledger_version':
        parsed_unknown_ledger_version: dict[str, Any] = {'kind': 'unknown_ledger_version'}
        parsed_unknown_ledger_version['version'] = _expect_wire_int(_require_wire_field(data, 'version', 'AttentionStartPassDecision'), 'AttentionStartPassDecision.unknown_ledger_version.version')
        return parsed_unknown_ledger_version
    if tag == 'unreadable_row':
        parsed_unreadable_row: dict[str, Any] = {'kind': 'unreadable_row'}
        return parsed_unreadable_row
    if tag == 'stale_row':
        parsed_stale_row: dict[str, Any] = {'kind': 'stale_row'}
        return parsed_stale_row
    if tag == 'continuity_witness_failed':
        parsed_continuity_witness_failed: dict[str, Any] = {'kind': 'continuity_witness_failed'}
        return parsed_continuity_witness_failed
    if tag == 'witness_not_held':
        parsed_witness_not_held: dict[str, Any] = {'kind': 'witness_not_held'}
        return parsed_witness_not_held
    if tag == 'commit_not_known':
        parsed_commit_not_known: dict[str, Any] = {'kind': 'commit_not_known'}
        return parsed_commit_not_known
    if tag == 'store_error':
        parsed_store_error: dict[str, Any] = {'kind': 'store_error'}
        return parsed_store_error
    # A `kind` this SDK does not know: kept as it came.
    return dict(data)


def parse_attention_marked_by_view(value: Any) -> "AttentionMarkedByView":
    """Wire parser for AttentionMarkedByView (K21): a variant this SDK knows is parsed
    fail-closed; an object whose `writer` it does not know is kept as it came.
    """
    data = _expect_wire_object(value, 'AttentionMarkedByView')
    tag = _expect_wire_str(_require_wire_field(data, 'writer', 'AttentionMarkedByView'), 'AttentionMarkedByView.writer')
    if tag == 'not_marked':
        parsed_not_marked: dict[str, Any] = {'writer': 'not_marked'}
        return parsed_not_marked
    if tag == 'member':
        parsed_member: dict[str, Any] = {'writer': 'member'}
        parsed_member['owner'] = WorkOwnerKey.from_wire(_require_wire_field(data, 'owner', 'AttentionMarkedByView'))
        return parsed_member
    if tag == 'host_operator':
        parsed_host_operator: dict[str, Any] = {'writer': 'host_operator'}
        parsed_host_operator['principal'] = _expect_wire_str(_require_wire_field(data, 'principal', 'AttentionMarkedByView'), 'AttentionMarkedByView.host_operator.principal')
        return parsed_host_operator
    # A `writer` this SDK does not know: kept as it came.
    return dict(data)


def parse_work_wait_ended_by(value: Any) -> "WorkWaitEndedBy":
    """Wire parser for WorkWaitEndedBy, a status word: a word this version does
    not know is kept as it is; a value that is no string is refused."""
    return _expect_wire_str(value, 'WorkWaitEndedBy')


def parse_work_wait_on(value: Any) -> "WorkWaitOn":
    """Wire parser for WorkWaitOn, a status word: a word this version does
    not know is kept as it is; a value that is no string is refused."""
    return _expect_wire_str(value, 'WorkWaitOn')


def parse_work_wait_wake_state(value: Any) -> "WorkWaitWakeState":
    """Wire parser for WorkWaitWakeState, a status word: a word this version does
    not know is kept as it is; a value that is no string is refused."""
    return _expect_wire_str(value, 'WorkWaitWakeState')


def parse_work_wait_state(value: Any) -> "WorkWaitState":
    """Wire parser for WorkWaitState, a status word: a word this version does
    not know is kept as it is; a value that is no string is refused."""
    return _expect_wire_str(value, 'WorkWaitState')


def parse_work_wait_condition(value: Any) -> "WorkWaitCondition":
    """Wire parser for WorkWaitCondition, a status word: a word this version does
    not know is kept as it is; a value that is no string is refused."""
    return _expect_wire_str(value, 'WorkWaitCondition')


def parse_work_owner_kind(value: Any) -> "WorkOwnerKind":
    """Fail-closed wire parser for WorkOwnerKind (K21)."""
    return _expect_wire_enum(value, ('principal', 'agent', 'session', 'mob', 'label',), 'WorkOwnerKind')
