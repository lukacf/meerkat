// Generated wire types for Meerkat SDK
// Contract version: 0.9.43

import { MeerkatError } from "./errors.js";

export const CONTRACT_VERSION = "0.9.43";

export type Value = unknown;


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
    throw wireParseError(context, `missing required field \`${key}\``);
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
    throw wireParseError(context, `expected constant \`${String(expected)}\``);
  }
  return value;
}

export interface WireUsage {
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_creation_tokens?: number;
  cache_read_tokens?: number;
  reasoning_tokens?: number;
}

export interface WireTurnUsage extends WireUsage {
  accounting: {
    provider: string;
    model: string;
    presented_tokens: number;
    convention: string;
    aggregation: string;
  };
}

export interface WireRunResult {
  session_id: string;
  session_ref?: string;
  text: string;
  turns: number;
  tool_calls: number;
  usage: WireUsage;
  run_usage?: WireUsage;
  request_usage?: WireTurnUsage[];
  terminal_cause_kind?: string;
  structured_output?: unknown;
  extraction_error?: { last_output: string; attempts: number; reason: string };
  schema_warnings?: Array<{ provider: string; path: string; message: string }>;
  reasoning_effort?: { requested: string; sent: Array<{ level: string; provider: string; model: string; route: { backend: string; api: string }; fields: string[]; facts: string; decided_by: string; requests: number }> };
}

export interface WireSkillResolutionFailure {
  skill_key?: SkillKey;
  reason: { reason_type: string } & Record<string, unknown>;
}

export interface WireRunAnswer extends WireRunResult {
  skill_resolution_failures?: WireSkillResolutionFailure[];
}

export interface WireToolResult {
  tool_use_id: string;
  content: WireToolResultContent;
  is_error?: boolean;
  settlement_failures?: ToolDispatchSettlementFailure[];
}

export interface WireSessionHistory {
  session_id: string;
  session_ref?: string;
  message_count: number;
  offset: number;
  limit?: number;
  has_more: boolean;
  messages: WireSessionMessage[];
}

export interface WireEvent {
  session_id: string;
  sequence: number;
  event: Record<string, unknown>;
  contract_version: string;
}

export interface CapabilityEntry {
  id: string;
  description: string;
  status: string;
}

export interface CapabilitiesResponse {
  contract_version: string;
  capabilities: CapabilityEntry[];
}

export interface CommsParams {
  keep_alive?: boolean | null;
  comms_name?: string;
  peer_meta?: Record<string, unknown>;
}

export interface SkillsParams {
  skills_enabled: boolean;
  skill_refs: Array<{ source_uuid: string; skill_name: string }>;
}

export type LiveBridgeEffectKind = "model_computation" | "read_only_memory_snapshot" | "tool_dispatch" | "durable_memory_mutation" | "comms" | "helper_spawn" | "external_io";

export type LiveBridgeEffectOutcome = "committed" | "failed" | "unknown";

export type ToolDispatchAdmissionSource = "configured_gate" | "context_gate" | "authorization_audit";

export type ToolDispatchTerminalErrorKind = "not_found" | "unavailable" | "invalid_arguments" | "execution_failed" | "timeout" | "access_denied" | "authorization_refused" | "operation_observation_unavailable" | "operation_authorization_unavailable" | "policy_denied" | "policy_indeterminate" | "other" | "callback_pending" | "confinement_refused" | "hook_denied" | "outcome_uncertain" | "review_unsatisfied" | "review_unavailable" | "hook_launch_refused";

export interface ToolDispatchSettlementFailure {
  admission_source: ToolDispatchAdmissionSource;
  effect_kind: LiveBridgeEffectKind;
  failure_kind: ToolDispatchTerminalErrorKind;
  physical_outcome: LiveBridgeEffectOutcome;
}

export type PrincipalId = string;

export type TrustDomainId = string;

export type PrincipalKind = "human" | "personal_agent" | "shared_agent" | "runtime_host" | "service_account";

export interface PrincipalQualificationUnqualified {
  kind: "unqualified";
}

export interface PrincipalQualificationQualified {
  kind: "qualified";
  trust_domain_id: TrustDomainId;
}

export type PrincipalQualification = PrincipalQualificationUnqualified | PrincipalQualificationQualified;

export interface GrantScopeRealm {
  realm_id: string;
  scope_type: "realm";
}

export interface GrantScopeSession {
  scope_type: "session";
  session_id: string;
}

export interface GrantScopeMob {
  mob_id: string;
  scope_type: "mob";
}

export interface GrantScopeAuthBinding {
  binding_id: BindingId;
  profile_id?: ProfileId | null;
  realm_id: RealmId;
  scope_type: "auth_binding";
}

export interface GrantScopeApplication {
  id: string;
  namespace: string;
  scope_type: "application";
}

export type GrantScope = GrantScopeRealm | GrantScopeSession | GrantScopeMob | GrantScopeAuthBinding | GrantScopeApplication;

export type GrantAction = "observe" | "replay_events" | "request_approval" | "decide_approval" | "use_tool" | "manage_runtime" | "use_auth_binding";

export interface VisibilityClassPrivate {
  principal: PrincipalRef;
  visibility: "private";
}

export interface VisibilityClassScoped {
  scope: GrantScope;
  visibility: "scoped";
}

export type VisibilityClass = VisibilityClassPrivate | VisibilityClassScoped;

export interface PrincipalRef {
  id: PrincipalId;
  kind: PrincipalKind;
  qualification?: PrincipalQualification;
}

export interface ActingOnBehalfOf {
  actor: PrincipalRef;
  subject: PrincipalRef;
}

export interface AuthGrant {
  acting_on_behalf_of?: ActingOnBehalfOf | null;
  actions: GrantAction[];
  principal: PrincipalRef;
  scope: GrantScope;
}

export interface McpStdioConfig {
  args?: string[];
  command: string;
  cwd?: string | null;
  env?: Record<string, string>;
  secret_env?: string[];
}

export interface McpHttpConfig {
  headers?: Record<string, string>;
  oauth_account?: string | null;
  oauth_account_selection?: unknown | null;
  transport?: McpHttpTransport | null;
  url: string;
}

export type McpServerConfig =
  | ({ name: string; connect_timeout_secs?: number; tool_names?: Record<string, string> } & McpStdioConfig)
  | ({ name: string; connect_timeout_secs?: number; tool_names?: Record<string, string> } & McpHttpConfig);

export interface McpAddParams {
  persisted?: boolean;
  server_config: McpServerConfig;
  session_id: string;
}

export interface McpRemoveParams {
  persisted?: boolean;
  server_name: string;
  session_id: string;
}

export interface McpReloadParams {
  persisted?: boolean;
  server_name?: string | null;
  session_id: string;
}

export interface McpLiveOpResponse {
  applied_at_turn?: number | null;
  operation: "add" | "remove" | "reload";
  persisted: boolean;
  server_name?: string | null;
  session_id: string;
  status: "staged" | "applied" | "rejected";
}

export type SkillName = string;

export type SkillScope = "builtin" | "project" | "user";

export type SourceIdentityStatus = "active" | "disabled" | "retired";

export type SourceTransportKind = "embedded" | "filesystem" | "git" | "http" | "stdio";

export type SourceUuid = string;

export type ToolName = string;

export interface ToolChoiceAuto {
  mode: "auto";
}

export interface ToolChoiceRequired {
  mode: "required";
}

export interface ToolChoiceNone {
  mode: "none";
}

export interface ToolChoiceTool {
  mode: "tool";
  name: string;
}

export type ToolChoice = ToolChoiceAuto | ToolChoiceRequired | ToolChoiceNone | ToolChoiceTool;

export interface SkillEntry {
  description: string;
  is_active: boolean;
  key: SkillKey;
  name: string;
  scope: SkillScope;
  shadowed_by?: SkillSourceProvenance | null;
  source: SkillSourceProvenance;
}

export interface SkillKey {
  skill_name: SkillName;
  source_uuid: SourceUuid;
}

export interface SkillSourceProvenance {
  display_name: string;
  fingerprint: string;
  source_uuid: SourceUuid;
  status?: SourceIdentityStatus;
  transport_kind: SourceTransportKind;
}

export interface WireLiveHotSwapSkipReasonNoOpOrOverride {
  kind: "no_op_or_override";
}

export interface WireLiveHotSwapSkipReasonIdentityLookupFailed {
  error: string;
  kind: "identity_lookup_failed";
}

export type WireLiveHotSwapSkipReason = WireLiveHotSwapSkipReasonNoOpOrOverride | WireLiveHotSwapSkipReasonIdentityLookupFailed;

export interface WireLiveChannelRefreshFailureOpenConfigBuildFailed {
  error: string;
  kind: "open_config_build_failed";
}

export interface WireLiveChannelRefreshFailureSnapshotVersionFailed {
  error: string;
  kind: "snapshot_version_failed";
}

export interface WireLiveChannelRefreshFailureEnqueueFailed {
  error: string;
  kind: "enqueue_failed";
}

export interface WireLiveChannelRefreshFailureQueueAcceptanceRejected {
  error: string;
  kind: "queue_acceptance_rejected";
}

export type WireLiveChannelRefreshFailure = WireLiveChannelRefreshFailureOpenConfigBuildFailed | WireLiveChannelRefreshFailureSnapshotVersionFailed | WireLiveChannelRefreshFailureEnqueueFailed | WireLiveChannelRefreshFailureQueueAcceptanceRejected;

export interface WireLiveChannelCloseFailureSignalFailed {
  error: string;
  kind: "signal_failed";
}

export interface WireLiveChannelCloseFailureCloseAuthorityRejected {
  error: string;
  kind: "close_authority_rejected";
}

export interface WireLiveChannelCloseFailureCommitHandoffMissing {
  kind: "commit_handoff_missing";
}

export interface WireLiveChannelCloseFailureHostCommitFailed {
  error: string;
  kind: "host_commit_failed";
}

export type WireLiveChannelCloseFailure = WireLiveChannelCloseFailureSignalFailed | WireLiveChannelCloseFailureCloseAuthorityRejected | WireLiveChannelCloseFailureCommitHandoffMissing | WireLiveChannelCloseFailureHostCommitFailed;

export interface WireLiveHotSwapSkip {
  reason: WireLiveHotSwapSkipReason;
  session_id: string;
}

export interface WireLiveSwapFailure {
  error: string;
  session_id: string;
}

export interface WireLiveRefreshFailure {
  failure: WireLiveChannelRefreshFailure;
  session_id: string;
}

export interface WireLiveCloseFailure {
  failure: WireLiveChannelCloseFailure;
  session_id: string;
}

export interface WireLiveConfigPropagationReport {
  clean: boolean;
  close_failed: WireLiveCloseFailure[];
  closed: string[];
  refresh_failed: WireLiveRefreshFailure[];
  refreshed: string[];
  skipped: WireLiveHotSwapSkip[];
  swap_failed: WireLiveSwapFailure[];
  swapped: string[];
}

export interface CallbackToolDefinition {
  description: string;
  execution?: CallbackToolExecution | null;
  input_schema: unknown;
  name: ToolName;
}

export interface ConfigEnvelope {
  backend?: string | null;
  config: unknown;
  generation: number;
  instance_id?: string | null;
  realm_id?: string | null;
  resolved_paths?: Record<string, unknown> | null;
}

export interface ConfigPatchParams {
  expected_generation?: number | null;
  patch?: unknown;
}

export interface ConfigWriteResult {
  backend?: string | null;
  config: unknown;
  generation: number;
  instance_id?: string | null;
  live_propagation?: WireLiveConfigPropagationReport | null;
  realm_id?: string | null;
  resolved_paths?: Record<string, unknown> | null;
}

export interface InterruptResult {
  interrupted: boolean;
  result: "interrupted" | "staged_noop";
  session_id: string;
}

export interface ServerCapabilities {
  contract_version: string;
  methods: string[];
  server_info: Record<string, unknown>;
}

export interface SkillListResponse {
  skills: SkillEntry[];
}

export interface ToolsRegisterParams {
  tools: CallbackToolDefinition[];
}

export interface ToolsRegisterResult {
  registered: number;
}

export interface WorkEventsResult {
  event_high_water_mark?: number | null;
  events: unknown[];
  next_after_seq?: number | null;
  truncated?: boolean | null;
}

export interface WorkItemsResult {
  anchor_event_seq?: number | null;
  changed_since_anchor?: boolean | null;
  items: unknown[];
  next_cursor?: string | null;
  total_items?: number | null;
  truncated?: boolean | null;
}

export type ConfigSetParams = Record<string, unknown>;

export interface WireMcpAuthTarget {
  oauth_account?: string | null;
  oauth_account_selection?: "discover" | "unverified" | null;
  server_name: string;
  server_url: string;
}

export interface WireMcpAuthAttempt {
  expires_at: string;
  phase: "pending";
  ref: string;
}

export interface WireConnectorSlot {
  realm_id: string;
  slot_id: string;
}

export interface WireConnectorAccountSelectionKnown {
  account: string;
  mode: "known";
}

export interface WireConnectorAccountSelectionDiscover {
  mode: "discover";
}

export type WireConnectorAccountSelection = WireConnectorAccountSelectionKnown | WireConnectorAccountSelectionDiscover;

export interface WireConnectorAuthTarget {
  account_selection: WireConnectorAccountSelection;
  client: string;
  client_auth_profile?: string | null;
  issuer: string;
  resource: string;
  scopes: string[];
  slot: WireConnectorSlot;
  strategy_id: string;
}

export interface WireConnectorVerifiedAccount {
  issuer: string;
  strategy_id: string;
  subject: string;
}

export interface WireScopeEvidenceTokenEndpointResponse {
  kind: "token_endpoint_response";
}

export interface WireScopeEvidenceRetainedOnRefresh {
  granted_at: string;
  kind: "retained_on_refresh";
}

export type WireScopeEvidence = WireScopeEvidenceTokenEndpointResponse | WireScopeEvidenceRetainedOnRefresh;

export type WireAuthErrorReason = "realm_not_found" | "binding_not_found" | "mcp_server_not_configured" | "account_selection_required" | "unknown_strategy" | "device_poll_in_progress" | "device_code_already_admitted" | "device_expiry_invalid" | "missing_scopes" | "slot_occupied" | "slot_account_mismatch" | "slot_context_mismatch" | "slot_mode_mismatch" | "unverified_connector_publication" | "reauth_required" | "configuration_invalid" | "credential_access_denied" | "credential_interaction_required" | "credential_access_pending" | "credential_store_unavailable" | "invalid_target" | "binding_invalid" | "binding_inherited" | "flow_unsupported" | "mcp_server_mismatch" | "attempt_missing" | "attempt_mismatch" | "account_mismatch" | "credential_mismatch" | "verification_unavailable" | "authorization_required" | "callback_unavailable" | "upstream_failure" | "infrastructure" | "commit_unsettled";

export type WireAuthErrorDetail = "remote_custody_required" | "upstream_timeout" | "upstream_timeout_after_code";

export interface WireAuthErrorData {
  detail?: WireAuthErrorDetail | null;
  reason: WireAuthErrorReason;
}

export interface WireAuthErrorBody {
  detail?: WireAuthErrorDetail | null;
  error: string;
  reason: WireAuthErrorReason;
}

export type ConsentNoticeKind = "requested" | "approved" | "denied" | "used" | "withdrawn";

export type InstructionActivationDisposition = unknown;

export type InstructionActivationExpectation = unknown;

export type InstructionActivationId = unknown;

export type InstructionContentDigest = unknown;

export type InstructionKey = unknown;

export type InstructionNamespace = unknown;

export type InstructionRevisionId = unknown;

export interface SessionExternalEventEnvelopeGenericJson {
  blocks?: WireContentBlock[] | null;
  event_type: string;
  kind: "generic_json";
  payload: unknown;
}

export interface SessionExternalEventEnvelopePeerResponseTerminal {
  display_name?: PeerName | null;
  kind: "peer_response_terminal";
  peer_id: PeerId;
  request_id: string;
  result: unknown;
  status: "completed" | "failed" | "cancelled";
}

export type SessionExternalEventEnvelope = SessionExternalEventEnvelopeGenericJson | SessionExternalEventEnvelopePeerResponseTerminal;

export interface SessionExternalEventParamsGenericJson {
  idempotency_key?: string | null;
  session_id: string;
  blocks?: WireContentBlock[] | null;
  event_type: string;
  kind: "generic_json";
  payload: unknown;
}

export interface SessionExternalEventParamsPeerResponseTerminal {
  idempotency_key?: string | null;
  session_id: string;
  display_name?: PeerName | null;
  kind: "peer_response_terminal";
  peer_id: PeerId;
  request_id: string;
  result: unknown;
  status: "completed" | "failed" | "cancelled";
}

export type SessionExternalEventParams = SessionExternalEventParamsGenericJson | SessionExternalEventParamsPeerResponseTerminal;

export interface WireRunStopReceiptStopped {
  contributors: WireRunStopContributor[];
  outcome: "stopped";
  run_id: string;
}

export interface WireRunStopReceiptNotCurrent {
  current_run_id?: string | null;
  outcome: "not_current";
  run_id: string;
}

export interface WireRunStopReceiptNotStoppable {
  outcome: "not_stoppable";
  run_id: string;
  state: WireRuntimeState;
}

export type WireRunStopReceipt = WireRunStopReceiptStopped | WireRunStopReceiptNotCurrent | WireRunStopReceiptNotStoppable;

export type WireRunStopCompletion = "completed" | "completed_without_result" | "callback_pending" | "cancelled" | "abandoned" | "abandoned_with_error" | "completed_with_finalization_failure" | "runtime_terminated";

export type WireInputTerminalOutcome = "completed" | "abandoned" | "superseded" | "coalesced" | "cancelled";

export type WireCompactionRequestOutcome = "requested" | "already_requested";

export interface WireQueuedInputRecallAbandoned {
  attempt_count?: number;
  input_id: string;
  outcome: "abandoned";
}

export interface WireQueuedInputRecallNotQueued {
  input_id: string;
  outcome: "not_queued";
  phase: "accepted" | "queued" | "staged" | "applied" | "applied_pending_consumption" | "consumed" | "superseded" | "coalesced" | "abandoned";
  run_id?: string | null;
}

export interface WireQueuedInputRecallAlreadyTerminal {
  input_id: string;
  outcome: "already_terminal";
  terminal: WireInputTerminalOutcome;
}

export type WireQueuedInputRecall = WireQueuedInputRecallAbandoned | WireQueuedInputRecallNotQueued | WireQueuedInputRecallAlreadyTerminal;

export interface WireDeviceCompleteResultPending {
  state: "pending";
}

export interface WireDeviceCompleteResultSlowDown {
  state: "slow_down";
}

export interface WireDeviceCompleteResultAccessDenied {
  state: "access_denied";
}

export interface WireDeviceCompleteResultExpired {
  state: "expired";
}

export interface WireDeviceCompleteResultReady {
  auth_binding: WireAuthBindingRef;
  binding_id: string;
  expires_at?: string | null;
  has_refresh_token: boolean;
  profile_id: string;
  provider: "anthropic" | "openai" | "google" | "copilot";
  realm_id: string;
  scopes: string[];
  state: "ready";
}

export type WireDeviceCompleteResult = WireDeviceCompleteResultPending | WireDeviceCompleteResultSlowDown | WireDeviceCompleteResultAccessDenied | WireDeviceCompleteResultExpired | WireDeviceCompleteResultReady;

export interface AuthLogoutParamsBindingIdParams {
  binding_id: string;
  profile_id?: string | null;
  realm_id: string;
}

export interface AuthLogoutParamsMcpLoginTarget {
  mcp: WireMcpAuthTarget;
}

export type AuthLogoutParams = AuthLogoutParamsBindingIdParams | AuthLogoutParamsMcpLoginTarget;

export interface AuthStatusParamsBindingIdParams {
  binding_id: string;
  profile_id?: string | null;
  realm_id: string;
}

export interface AuthStatusParamsMcpLoginTarget {
  mcp: WireMcpAuthTarget;
}

export interface AuthStatusParamsConnectorSlotTarget {
  connector: WireConnectorSlot;
}

export type AuthStatusParams = AuthStatusParamsBindingIdParams | AuthStatusParamsMcpLoginTarget | AuthStatusParamsConnectorSlotTarget;

export interface LoginCancelParamsMcpLoginCancelParams {
  mcp: WireMcpAuthTarget;
  state: string;
}

export interface LoginCancelParamsMcpLoginCancelAttemptParams {
  attempt_ref: string;
  mcp: WireMcpAuthTarget;
}

export interface LoginCancelParamsConnectorLoginCancelParams {
  connector: WireConnectorSlot;
  state: string;
}

export type LoginCancelParams = LoginCancelParamsMcpLoginCancelParams | LoginCancelParamsMcpLoginCancelAttemptParams | LoginCancelParamsConnectorLoginCancelParams;

export interface LoginCompleteParamsProviderLoginTarget {
  code: string;
  host_attempt_handle?: string | null;
  iss?: string | null;
  redirect_uri: string;
  state: string;
  binding_id: string;
  profile_id?: string | null;
  provider: "anthropic" | "openai" | "google" | "copilot";
  realm_id: string;
}

export interface LoginCompleteParamsMcpLoginTarget {
  code: string;
  host_attempt_handle?: string | null;
  iss?: string | null;
  redirect_uri: string;
  state: string;
  mcp: WireMcpAuthTarget;
}

export interface LoginCompleteParamsConnectorLoginTarget {
  code: string;
  host_attempt_handle?: string | null;
  iss?: string | null;
  redirect_uri: string;
  state: string;
  connector: WireConnectorAuthTarget;
}

export type LoginCompleteParams = LoginCompleteParamsProviderLoginTarget | LoginCompleteParamsMcpLoginTarget | LoginCompleteParamsConnectorLoginTarget;

export interface LoginStartParamsProviderLoginTarget {
  redirect_uri: string;
  binding_id: string;
  profile_id?: string | null;
  provider: "anthropic" | "openai" | "google" | "copilot";
  realm_id: string;
}

export interface LoginStartParamsMcpLoginTarget {
  redirect_uri: string;
  mcp: WireMcpAuthTarget;
}

export interface LoginStartParamsConnectorLoginTarget {
  redirect_uri: string;
  connector: WireConnectorAuthTarget;
}

export type LoginStartParams = LoginStartParamsProviderLoginTarget | LoginStartParamsMcpLoginTarget | LoginStartParamsConnectorLoginTarget;

export interface WireAuthLogoutResultAuthProfileCleared {
  auth_binding: WireAuthBindingRef;
  binding_id: string;
  cleared: boolean;
  profile_id: string;
  realm_id: string;
}

export interface WireAuthLogoutResultMcpLoggedOut {
  cleared: boolean;
  mcp: WireMcpAuthTarget;
}

export type WireAuthLogoutResult = WireAuthLogoutResultAuthProfileCleared | WireAuthLogoutResultMcpLoggedOut;

export interface WireAuthStatusResultAuthStatusDetail {
  account_id?: string | null;
  auth_binding: WireAuthBindingRef;
  auth_method: string;
  binding_id: string;
  credential_observation?: "not_observed" | "owner_busy" | "pending" | "denied" | "interaction_required" | "unavailable" | null;
  expires_at?: string | null;
  has_refresh_token: boolean;
  last_refresh_at?: string | null;
  profile_id: string;
  provider: string;
  realm_id: string;
  state: "valid" | "expiring" | "expired" | "reauth_required" | "refresh_failed" | "released" | "absent" | "missing_credential";
}

export interface WireAuthStatusResultMcpAuthStatus {
  account_id?: string | null;
  account_verification: "verified" | "unverified" | "legacy";
  attempt?: WireMcpAuthAttempt | null;
  expires_at?: string | null;
  mcp: WireMcpAuthTarget;
  phase: "authorized" | "reauth_required" | "authorization_required";
}

export interface WireAuthStatusResultConnectorAuthStatus {
  connector: WireConnectorSlot;
  expires_at?: string | null;
  has_refresh_token: boolean;
  phase: "authorized" | "reauth_required" | "authorization_required";
  scope_evidence?: WireScopeEvidence | null;
  scopes?: string[];
  verified_account?: WireConnectorVerifiedAccount | null;
}

export type WireAuthStatusResult = WireAuthStatusResultAuthStatusDetail | WireAuthStatusResultMcpAuthStatus | WireAuthStatusResultConnectorAuthStatus;

export interface WireLoginCancelledMcpLoginTarget {
  cancelled: boolean;
  mcp: WireMcpAuthTarget;
}

export interface WireLoginCancelledConnectorSlotTarget {
  cancelled: boolean;
  connector: WireConnectorSlot;
}

export type WireLoginCancelled = WireLoginCancelledMcpLoginTarget | WireLoginCancelledConnectorSlotTarget;

export interface ToolGrantSubjectSession {
  kind: "session";
  session_id: string;
}

export interface ToolGrantSubjectIdentity {
  identity: string;
  kind: "identity";
  mob_id: string;
}

export type ToolGrantSubjectRequest = ToolGrantSubjectSession | ToolGrantSubjectIdentity;

export interface ToolGrantTargetTool {
  kind: "tool";
  name: string;
}

export interface ToolGrantTargetFamily {
  family: string;
  kind: "family";
}

export interface ToolGrantTargetMcpServer {
  kind: "mcp_server";
  server: string;
  tools?: string[] | null;
}

export type ToolGrantTargetRequest = ToolGrantTargetTool | ToolGrantTargetFamily | ToolGrantTargetMcpServer;

export interface ToolGrantScopeWindow {
  kind: "window";
}

export interface ToolGrantScopeCurrentRun {
  kind: "current_run";
}

export type ToolGrantScopeRequest = ToolGrantScopeWindow | ToolGrantScopeCurrentRun;

export interface WireToolGrantSubjectSession {
  kind: "session";
  session_id: string;
}

export interface WireToolGrantSubjectIdentity {
  identity: string;
  kind: "identity";
  mob_id: string;
}

export interface WireToolGrantSubjectUnknown {
  kind: "unknown";
}

export type WireToolGrantSubject = WireToolGrantSubjectSession | WireToolGrantSubjectIdentity | WireToolGrantSubjectUnknown;

export interface WireToolGrantTargetTool {
  kind: "tool";
  name: string;
}

export interface WireToolGrantTargetFamily {
  family: string;
  kind: "family";
  names?: string[];
}

export interface WireToolGrantTargetMcpServer {
  kind: "mcp_server";
  server: string;
  tools?: string[] | null;
}

export interface WireToolGrantTargetUnknown {
  kind: "unknown";
}

export type WireToolGrantTarget = WireToolGrantTargetTool | WireToolGrantTargetFamily | WireToolGrantTargetMcpServer | WireToolGrantTargetUnknown;

export interface WireToolGrantIssuerOperator {
  caller?: string | null;
  decision_ref?: string | null;
  kind: "operator";
}

export interface WireToolGrantIssuerApproval {
  approval_id: string;
  kind: "approval";
}

export interface WireToolGrantIssuerUnknown {
  kind: "unknown";
}

export type WireToolGrantIssuer = WireToolGrantIssuerOperator | WireToolGrantIssuerApproval | WireToolGrantIssuerUnknown;

export interface WireToolGrantScopeWindow {
  kind: "window";
}

export interface WireToolGrantScopeCurrentRun {
  kind: "current_run";
  run_id: string;
}

export interface WireToolGrantScopeUnknown {
  kind: "unknown";
}

export type WireToolGrantScope = WireToolGrantScopeWindow | WireToolGrantScopeCurrentRun | WireToolGrantScopeUnknown;

export type WireToolGrantStatus = "active" | "expired" | "revoked" | "requested" | "declined" | "run_ended" | "unknown";

export type WireToolGrantExpiryDriver = "timer" | "boundary" | "dispatch" | "read" | "revoke" | "run" | "recovery" | "build" | "unknown";

export type WireToolGrantRefusalKind = "required" | "expired" | "revoked" | "unavailable" | "unknown";

export interface WireToolGrantAuditEventGranted {
  expires_at_ms: number;
  grant_id: string;
  issuer: WireToolGrantIssuer;
  kind: "granted";
  reason?: string | null;
  scope?: WireToolGrantScope;
  target: WireToolGrantTarget;
}

export interface WireToolGrantAuditEventExpired {
  driver: WireToolGrantExpiryDriver;
  expires_at_ms: number;
  grant_id: string;
  kind: "expired";
  observed_at_ms: number;
}

export interface WireToolGrantAuditEventRevoked {
  actor?: string | null;
  grant_id: string;
  kind: "revoked";
  observed_at_ms: number;
  reason?: string | null;
}

export interface WireToolGrantAuditEventRefused {
  call_id: string;
  grant_id?: string | null;
  kind: "refused";
  reason: WireToolGrantRefusalKind;
  run_id?: string | null;
  tool: string;
}

export interface WireToolGrantAuditEventRunEnded {
  driver: WireToolGrantExpiryDriver;
  grant_id: string;
  kind: "run_ended";
  observed_at_ms: number;
  run_id: string;
}

export interface WireToolGrantAuditEventUnknown {
  kind: "unknown";
}

export type WireToolGrantAuditEvent = WireToolGrantAuditEventGranted | WireToolGrantAuditEventExpired | WireToolGrantAuditEventRevoked | WireToolGrantAuditEventRefused | WireToolGrantAuditEventRunEnded | WireToolGrantAuditEventUnknown;

export type WireToolGrantApplies = "now" | "not_mounted" | "at_next_build" | "unknown";

export type InstructionSetErrorCode = "invalid_request" | "digest_mismatch" | "stale_revision" | "revision_conflict" | "unknown_slot" | "slot_limit_exceeded" | "body_too_large" | "active_set_budget_exceeded" | "owned_by_mob" | "owned_by_session" | "owned_by_other_mob" | "slot_managed_by_activation" | "durability_unavailable" | "mob_terminal" | "malformed_instruction_history" | "prepared_authorization_required";

export type InstructionEffect = "absent" | "active";

export type InstructionEntryKind = "delta" | "snapshot";

export type WireInstructionPendingReason = "awaiting_run_start" | "leading_prefix_only_lowering" | "lowering_unavailable" | "session_unborn" | "delivery_owed";

export type WireInstructionBlockReason = "member_host_unsupported" | "slot_managed_by_activation" | "durability_unavailable" | "owned_by_session" | "owned_by_other_mob";

export type WireInstructionResidency = "live" | "dormant" | "unborn";

export type WireInstructionLowering = "mid_conversation" | "leading_prefix_only" | "unavailable";

export type WireSessionInstructionDisposition = "recorded" | "duplicate";

export type WireMobInstructionDisposition = "committed" | "duplicate";

export interface WireInstructionTargetMob {
  kind: "mob";
}

export interface WireInstructionTargetProfile {
  kind: "profile";
  profile: string;
}

export interface WireInstructionTargetMember {
  agent_identity: string;
  include_forks?: boolean;
  kind: "member";
}

export type WireInstructionTarget = WireInstructionTargetMob | WireInstructionTargetProfile | WireInstructionTargetMember;

export interface WireInstructionSlotStateEffective {
  state: "effective";
}

export interface WireInstructionSlotStatePending {
  reason: WireInstructionPendingReason;
  state: "pending";
}

export interface WireInstructionSlotStateBlocked {
  reason: WireInstructionBlockReason;
  state: "blocked";
}

export interface WireInstructionSlotStateNotTargeted {
  state: "not_targeted";
}

export type WireInstructionSlotState = WireInstructionSlotStateEffective | WireInstructionSlotStatePending | WireInstructionSlotStateBlocked | WireInstructionSlotStateNotTargeted;

export interface WireInstructionTargetOwnerUnowned {
  kind: "unowned";
}

export interface WireInstructionTargetOwnerSession {
  kind: "session";
}

export interface WireInstructionTargetOwnerMob {
  agent_identity: string;
  kind: "mob";
  mob_id: string;
}

export type WireInstructionTargetOwner = WireInstructionTargetOwnerUnowned | WireInstructionTargetOwnerSession | WireInstructionTargetOwnerMob;

export interface WireMemberInstructionDeliveryStateCurrent {
  state: "current";
}

export interface WireMemberInstructionDeliveryStateOwed {
  generation: number;
  last_failure?: string | null;
  state: "owed";
}

export interface WireMemberInstructionDeliveryStateBlocked {
  reason: WireInstructionBlockReason;
  state: "blocked";
}

export type WireMemberInstructionDeliveryState = WireMemberInstructionDeliveryStateCurrent | WireMemberInstructionDeliveryStateOwed | WireMemberInstructionDeliveryStateBlocked;

export interface WireInstructionEffectiveReadOk {
  status: "ok";
}

export interface WireInstructionEffectiveReadUnreadable {
  reason: string;
  status: "unreadable";
}

export type WireInstructionEffectiveRead = WireInstructionEffectiveReadOk | WireInstructionEffectiveReadUnreadable;

export type WireGuidanceStatus = "given" | "deferred" | "unavailable" | "not_applicable";

export type WireGuidanceRoad = "birth" | "run_start";

export type WireGuidanceReason = "awaiting_run_start" | "folded" | "governed_host" | "skills_unavailable" | "unresolved" | "awaiting_first_run";

export interface DecisionAudienceApprover {
  approver_id: string;
  kind: "approver";
}

export interface DecisionAudienceReviewer {
  kind: "reviewer";
  reviewer: string;
}

export type DecisionAudienceRequest = DecisionAudienceApprover | DecisionAudienceReviewer;

export type WireDecisionPhase = "open" | "approved" | "rejected" | "expired" | "withdrawn" | "executed" | "execution_refused" | "unknown";

export type WireDecisionStage = "human" | "review" | "unknown";

export type WireDecisionNoticeState = "not_required" | "not_due" | "owed" | "delivered" | "failed" | "unknown";

export type WireDecisionNoticeEvent = "presented" | "unknown";

export type WireDecisionTier = "human" | "review" | "unknown";

export type WireDecisionAssurance = "person_authenticated" | "service_credential" | "device_trusted" | "unknown";

export type WireDecisionReviewVerdict = "allow" | "deny" | "escalate" | "unknown";

export interface WirePresentationAudienceApprover {
  approver_id: string;
  kind: "approver";
}

export interface WirePresentationAudienceReviewer {
  kind: "reviewer";
  reviewer: string;
}

export interface WirePresentationAudienceUnknown {
  kind: "unknown";
}

export type WirePresentationAudience = WirePresentationAudienceApprover | WirePresentationAudienceReviewer | WirePresentationAudienceUnknown;

export interface WireAskUserAnswerChoice {
  choice_id: string;
  kind: "choice";
}

export interface WireAskUserAnswerFreeText {
  kind: "free_text";
  text: string;
}

export interface WireAskUserAnswerUnanswered {
  kind: "unanswered";
}

export interface WireAskUserAnswerUnknown {
  kind: "unknown";
}

export type WireAskUserAnswer = WireAskUserAnswerChoice | WireAskUserAnswerFreeText | WireAskUserAnswerUnanswered | WireAskUserAnswerUnknown;

export interface WireAskUserQuestionAnswer {
  answer: WireAskUserAnswer;
  question_id: string;
}

export interface WireDecisionAnswerAskUser {
  answers: WireAskUserQuestionAnswer[];
  kind: "ask_user";
}

export interface WireDecisionAnswerUnknown {
  kind: "unknown";
}

export type WireDecisionAnswer = WireDecisionAnswerAskUser | WireDecisionAnswerUnknown;

export interface WireDecisionEvidenceHuman {
  answer?: WireDecisionAnswer | null;
  approve: boolean;
  approver_id: string;
  assurance: WireDecisionAssurance;
  decider: string;
  event_ref: string;
  ingress: string;
  kind: "human";
  observed_at_ms?: number | null;
  presentation?: Record<string, unknown> | null;
  presented_digest: string;
  reason?: string | null;
}

export interface WireDecisionEvidenceReview {
  feedback?: string | null;
  kind: "review";
  origin_session: string;
  presented_digest: string;
  reviewer: string;
  verdict: WireDecisionReviewVerdict;
  verdict_call_ref: string;
}

export interface WireDecisionEvidenceUnknown {
  kind: "unknown";
}

export type WireDecisionEvidence = WireDecisionEvidenceHuman | WireDecisionEvidenceReview | WireDecisionEvidenceUnknown;

export interface WireDecisionRefusalInvalidWindow {
  kind: "invalid_window";
}

export interface WireDecisionRefusalSelfReview {
  kind: "self_review";
}

export interface WireDecisionRefusalHoldConflict {
  kind: "hold_conflict";
}

export interface WireDecisionRefusalNotOpen {
  kind: "not_open";
}

export interface WireDecisionRefusalExpired {
  kind: "expired";
}

export interface WireDecisionRefusalSubjectChanged {
  kind: "subject_changed";
}

export interface WireDecisionRefusalPresentationIncomplete {
  kind: "presentation_incomplete";
}

export interface WireDecisionRefusalWrongAudience {
  kind: "wrong_audience";
}

export interface WireDecisionRefusalReviewStage {
  kind: "review_stage";
}

export interface WireDecisionRefusalHumanStage {
  kind: "human_stage";
}

export interface WireDecisionRefusalEvidenceRequired {
  kind: "evidence_required";
}

export interface WireDecisionRefusalNotEligible {
  kind: "not_eligible";
}

export interface WireDecisionRefusalSelfApproval {
  kind: "self_approval";
}

export interface WireDecisionRefusalWrongReviewer {
  kind: "wrong_reviewer";
}

export interface WireDecisionRefusalNotRequester {
  kind: "not_requester";
}

export interface WireDecisionRefusalNotApproved {
  kind: "not_approved";
}

export interface WireDecisionRefusalBindingMismatch {
  kind: "binding_mismatch";
}

export interface WireDecisionRefusalNotAuthorized {
  kind: "not_authorized";
}

export interface WireDecisionRefusalSettlementOwed {
  kind: "settlement_owed";
}

export interface WireDecisionRefusalNotOwed {
  kind: "not_owed";
}

export interface WireDecisionRefusalDecidedBeforePresentation {
  kind: "decided_before_presentation";
}

export type WireDecisionRefusal = WireDecisionRefusalInvalidWindow | WireDecisionRefusalSelfReview | WireDecisionRefusalHoldConflict | WireDecisionRefusalNotOpen | WireDecisionRefusalExpired | WireDecisionRefusalSubjectChanged | WireDecisionRefusalPresentationIncomplete | WireDecisionRefusalWrongAudience | WireDecisionRefusalReviewStage | WireDecisionRefusalHumanStage | WireDecisionRefusalEvidenceRequired | WireDecisionRefusalNotEligible | WireDecisionRefusalSelfApproval | WireDecisionRefusalWrongReviewer | WireDecisionRefusalNotRequester | WireDecisionRefusalNotApproved | WireDecisionRefusalBindingMismatch | WireDecisionRefusalNotAuthorized | WireDecisionRefusalSettlementOwed | WireDecisionRefusalNotOwed | WireDecisionRefusalDecidedBeforePresentation;

export interface WireDecisionErrorDataDecisionRefused {
  decision_refusal: WireDecisionRefusal;
  kind: "decision_refused";
}

export interface WireDecisionErrorDataDecisionNotFound {
  kind: "decision_not_found";
}

export interface WireDecisionErrorDataDecisionUnreadable {
  kind: "decision_unreadable";
}

export interface WireDecisionErrorDataCandidateLaunch {
  kind: "candidate_launch";
}

export interface WireDecisionErrorDataNoDecisionStore {
  kind: "no_decision_store";
}

export type WireDecisionErrorData = WireDecisionErrorDataDecisionRefused | WireDecisionErrorDataDecisionNotFound | WireDecisionErrorDataDecisionUnreadable | WireDecisionErrorDataCandidateLaunch | WireDecisionErrorDataNoDecisionStore;

export interface WireSkillRef {
  skill_name: SkillName;
  source_uuid: SourceUuid;
  kind: "structured";
}

export interface ActivateInstructionParams {
  activation: Record<string, unknown>;
  session_id: string;
}

export interface ApprovalDecideParams {
  actor: string;
  approval_id: string;
  decision: "approve" | "deny";
  provenance?: unknown;
  reason?: string | null;
}

export interface ApprovalGetParams {
  approval_id: string;
}

export interface ApprovalListParams {
  filter?: Record<string, unknown>;
}

export interface ApprovalListResult {
  approvals: Record<string, unknown>[];
}

export interface ApprovalRecord {
  allowed_decisions: ("approve" | "deny")[];
  approval_id: string;
  consent?: Record<string, unknown> | null;
  created_at: string;
  decision?: Record<string, unknown> | null;
  expires_at?: string | null;
  metadata: Record<string, unknown>;
  owner: Record<string, unknown>;
  proposed_action: Record<string, unknown>;
  request_body?: unknown;
  request_provenance?: unknown;
  requester: string;
  resource: Record<string, unknown>;
  risk: "low" | "medium" | "high" | "critical";
  status: "pending" | "approved" | "denied" | "expired" | "cancelled";
  updated_at: string;
}

export interface ApprovalRequestParams {
  allowed_decisions: ("approve" | "deny")[];
  expires_at?: string | null;
  metadata?: Record<string, unknown>;
  owner: Record<string, unknown>;
  proposed_action: Record<string, unknown>;
  request_body?: unknown;
  request_provenance?: unknown;
  requester: string;
  resource: Record<string, unknown>;
  risk: "low" | "medium" | "high" | "critical";
}

export interface ArchiveSessionParams {
  session_id: string;
}

export interface ArtifactDownloadParams {
  artifact_id: string;
  expected_media_type?: string | null;
}

export interface ArtifactDownloadResult {
  payload: Record<string, unknown>;
  record: Record<string, unknown>;
}

export interface ArtifactIdParams {
  artifact_id: string;
}

export interface ArtifactListParams {
  label_equals?: Record<string, string>;
  session_id?: string | null;
}

export interface ArtifactListResult {
  artifacts: Record<string, unknown>[];
}

export interface ArtifactRecord {
  artifact_id: string;
  artifact_type: "text" | "log" | "command_output" | "diff" | "patch" | "generated_file" | "test_report" | "screenshot" | "image" | "json" | "binary" | { other: string };
  content_handle: BlobRef | Record<string, unknown>;
  created_at: string;
  handle: Record<string, unknown>;
  hash?: string | null;
  media_type: string;
  metadata?: Record<string, unknown>;
  owner?: Record<string, unknown>;
  producer?: string | null;
  provenance?: Record<string, string>;
  size_bytes: number;
  title: string;
}

export interface BindingIdParams {
  binding_id: string;
  profile_id?: string | null;
  realm_id: string;
}

export interface BlobGetParams {
  blob_id: string;
}

export interface BlobPayload {
  blob_id: BlobId;
  data: string;
  media_type: string;
}

export interface ConsentNoticeParams {
  approval_id: string;
  kind: ConsentNoticeKind;
  presentation?: Record<string, unknown> | null;
  tool_call_id: string;
}

export interface ConsentPresentationParams {
  accepted_assurance: "device_trusted" | "person_authenticated";
  account?: string | null;
  action: Record<string, unknown>;
  expires_at: string;
  mandate?: string | null;
  risk: "low" | "medium" | "high" | "critical";
}

export interface CreateProfileParams {
  auth_method: string;
  binding_id: string;
  profile_id?: string | null;
  realm_id: string;
  secret: string;
}

export interface CreateScheduleRequest {
  condition?: string | null;
  description?: string | null;
  expires_at_utc?: string | null;
  labels?: Record<string, string>;
  misfire_policy?: Record<string, unknown>;
  missing_target_policy?: "skip" | "mark_misfired";
  name?: string | null;
  overdue?: "each" | "latest_only" | null;
  overlap_policy?: "allow_concurrent" | "skip_if_running";
  planning_horizon_days?: number | null;
  planning_horizon_occurrences?: number | null;
  read_at_wake?: Record<string, unknown>[] | null;
  successor?: string | null;
  target: Record<string, unknown>;
  trigger: Record<string, unknown>;
}

export interface CreateSessionParams {
  additional_instructions?: string[] | null;
  app_context?: unknown;
  auth_binding?: WireAuthBindingRef | null;
  budget_limits?: BudgetLimits | null;
  comms_name?: string | null;
  enable_builtins?: boolean | null;
  enable_memory?: boolean | null;
  enable_mob?: boolean | null;
  enable_schedule?: boolean | null;
  enable_shell?: boolean | null;
  enable_web_search?: boolean | null;
  enable_workgraph?: boolean | null;
  external_tools?: Record<string, unknown>[] | null;
  grant_gated_tools?: WireGrantGatedTools | null;
  hooks_override?: Record<string, unknown> | null;
  initial_turn?: "run_immediately" | "deferred" | null;
  injected_context?: ContentInput[] | null;
  keep_alive?: boolean;
  labels?: Record<string, string> | null;
  max_tokens?: number | null;
  model?: string | null;
  output_schema?: unknown;
  peer_meta?: Record<string, unknown> | null;
  preload_skills?: SkillKey[] | null;
  prompt: ContentInput;
  provider?: string | null;
  provider_params?: Record<string, unknown> | null;
  reasoning_effort?: "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | null;
  session_events?: boolean | null;
  shell_env?: Record<string, string> | null;
  skill_refs?: WireSkillRef[] | null;
  structured_output_retries?: number | null;
  system_prompt?: string | { action: "disable" } | null;
  tool_filter?: WireToolFilter | null;
  transient_turn_context?: string | null;
}

export interface DeferredCreateResult {
  session_id: string;
  session_ref?: string | null;
}

export interface DeviceCompleteParams {
  binding_id: string;
  device_code: string;
  profile_id?: string | null;
  provider: "anthropic" | "openai" | "google" | "copilot";
  realm_id: string;
}

export interface DeviceStartParams {
  binding_id: string;
  profile_id?: string | null;
  provider: "anthropic" | "openai" | "google" | "copilot";
  realm_id: string;
}

export interface EventsLatestCursorParams {
  scope: Record<string, unknown>;
}

export interface EventsLatestCursorResult {
  contract_version: ContractVersion;
  cursor: Record<string, unknown>;
}

export interface EventsListSinceParams {
  cursor?: Record<string, unknown> | null;
  limit?: number | null;
  scope: Record<string, unknown>;
}

export interface EventsListSinceResult {
  contract_version: ContractVersion;
  events?: Record<string, unknown>[];
  from_cursor: Record<string, unknown>;
  has_more: boolean;
  latest_cursor: Record<string, unknown>;
  scope: Record<string, unknown>;
}

export interface EventsSnapshotParams {
  scope: Record<string, unknown>;
}

export interface EventsSnapshotResult {
  contract_version: ContractVersion;
  cursor: Record<string, unknown>;
  scope: Record<string, unknown>;
  snapshot: Record<string, unknown>;
}

export interface ExportAtifParams {
  agent_name?: string | null;
  agent_version?: string | null;
  model_name?: string | null;
  session_id: string;
}

export interface ForkSessionAtParams {
  inherited_instructions?: "require_explicit_activation" | "reactivate_inherited" | "refuse" | null;
  message_index: number;
  running_behavior?: "reject";
  session_id: string;
  tool_access_policy?: WireToolAccessPolicy | null;
}

export interface ForkSessionReplaceParams {
  inherited_instructions?: "require_explicit_activation" | "reactivate_inherited" | "refuse" | null;
  message_index: number;
  replacement: WireTranscriptReplacement;
  running_behavior?: "reject";
  session_id: string;
  tool_access_policy?: WireToolAccessPolicy | null;
}

export interface HelpRequest {
  execution_mode?: "explain_only" | "plan_execution";
  max_tokens?: number | null;
  model?: string | null;
  prompt?: string | null;
  provider?: string | null;
  question: string;
}

export interface HelpResponse {
  extraction_error?: Record<string, unknown> | null;
  reasoning_effort?: Record<string, unknown> | null;
  request_usage?: Record<string, unknown>[];
  run_usage?: WireUsage | null;
  schema_warnings?: Record<string, unknown>[] | null;
  session_id: string;
  session_ref?: string | null;
  skill_diagnostics?: Record<string, unknown> | null;
  structured_output?: unknown;
  terminal_cause_kind?: "unknown" | "hook_denied" | "hook_failure" | "llm_failure" | "tool_failure" | "structured_output_validation_failed" | "budget_exhausted" | "time_budget_exceeded" | "retry_exhausted" | "turn_limit_reached" | "runtime_apply_failure" | "fatal_failure" | null;
  text: string;
  tool_calls: number;
  turns: number;
  usage: WireUsage;
}

export interface InjectSystemContextParams {
  content: Record<string, unknown>;
  idempotency_key?: string | null;
  session_id: string;
  source?: string | null;
}

export interface InjectSystemContextResult {
  status: "applied" | "duplicate";
}

export interface InstructionActivationIdentity {
  activation_id: string;
  origin_session_id: string;
  render_version: number;
  revision: Record<string, unknown>;
  supersedes?: string | null;
}

export interface InstructionActivationReadPage {
  key_state?: Record<string, unknown> | null;
  next_offset?: number | null;
  records: Record<string, unknown>[];
  session_id: string;
}

export interface InstructionActivationRecord {
  activation_ordinal: number;
  identity: InstructionActivationIdentity;
  projection_witness: Record<string, unknown>;
  session_id: string;
}

export interface InstructionActivationRequest {
  activation_id: string;
  body: string;
  expectation: Record<string, unknown>;
  revision: Record<string, unknown>;
  supersedes?: string | null;
}

export interface InstructionActivationReceipt {
  disposition: "applied" | "duplicate";
  record: InstructionActivationRecord;
}

export interface InstructionRevisionRef {
  content_sha256: string;
  key: string;
  namespace: string;
  revision_id: string;
}

export interface InterruptParams {
  session_id: string;
}

export interface StartTurnParams {
  additional_instructions?: string[] | null;
  auth_binding?: WireAuthBindingRef | Record<string, unknown> | null;
  injected_context?: ContentInput[] | null;
  keep_alive?: boolean | null;
  max_tokens?: null;
  model?: string | null;
  output_schema?: null;
  prompt: ContentInput;
  provider?: string | null;
  provider_params?: Record<string, unknown> | null;
  reasoning_effort?: "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | Record<string, unknown> | null;
  self_hosted_server_id?: string | null;
  session_events?: boolean | null;
  session_id: string;
  skill_refs?: WireSkillRef[] | null;
  structured_output_retries?: null;
  system_prompt?: string | null;
  transient_turn_context?: string | null;
  turn_tool_overlay?: PublicTurnToolOverlay | null;
}

export interface StopRunParams {
  reason: string;
  run_id: string;
  session_id: string;
}

export interface StopRunResult {
  receipt: WireRunStopReceipt;
  session_id: string;
}

export interface WireRunStopContributor {
  completion: WireRunStopCompletion;
  input_id: string;
  terminal?: WireInputTerminalOutcome | null;
}

export interface CompactSessionParams {
  session_id: string;
}

export interface CompactSessionResult {
  outcome: WireCompactionRequestOutcome;
  session_id: string;
}

export interface ListSessionTranscriptRevisionsParams {
  limit?: number | null;
  offset?: number | null;
  session_id: string;
}

export interface ListSessionsParams {
  labels?: Record<string, string> | null;
  limit?: number | null;
  offset?: number | null;
}

export interface ListSessionsResult {
  sessions: Record<string, unknown>[];
}

export interface ProvisionApiKeyParams {
  access_token: string;
  binding_id?: string | null;
  profile_id?: string | null;
  realm_id?: string | null;
}

export interface ReadInstructionActivationsParams {
  key?: string | null;
  limit?: number;
  namespace?: string | null;
  offset?: number | null;
  session_id: string;
}

export interface ReadSessionHistoryParams {
  limit?: number | null;
  offset?: number | null;
  session_id: string;
}

export interface ReadSessionParams {
  session_id: string;
}

export interface ReadSessionTranscriptRevisionParams {
  limit?: number | null;
  offset?: number | null;
  revision: string;
  session_id: string;
}

export interface SessionInputStateParams {
  selector: Record<string, unknown>;
  session_id: string;
}

export interface SessionInputStateSelector {
}

export interface SessionInputStateResult {
  state?: Record<string, unknown> | null;
}

export interface RecallInputParams {
  selector: SessionInputStateSelector;
  session_id: string;
}

export interface RecallInputResult {
  recall: WireQueuedInputRecall;
  session_id: string;
}

export interface RealmIdParams {
  realm_id: string;
}

export interface RestoreSessionTranscriptRevisionParams {
  actor?: string | null;
  expected_parent_revision?: string | null;
  reason: TranscriptRewriteReason;
  revision: string;
  running_behavior?: "reject";
  session_id: string;
}

export interface RewriteSessionTranscriptParams {
  actor?: string | null;
  expected_parent_revision?: string | null;
  reason: TranscriptRewriteReason;
  replacement: TranscriptRewriteMessage[];
  running_behavior?: "reject";
  selection: TranscriptRewriteSelection;
  session_id: string;
}

export interface RuntimeHostCapabilities {
  contract_version: ContractVersion;
  features: RuntimeHostFeatureFlags;
}

export interface RuntimeHostFeatureFlags {
  approvals: boolean;
  artifacts: boolean;
  blobs: boolean;
  comms: boolean;
  durable_jobs?: boolean;
  event_replay: boolean;
  external_members: boolean;
  mcp_live: boolean;
  mobs: boolean;
  multi_host_mobs?: boolean;
  runtime_backed_sessions: boolean;
  schedules: boolean;
  secure_remote_rpc: boolean;
  session_events: boolean;
  session_streams: boolean;
  skills: boolean;
}

export interface RuntimeHostHealth {
  checks?: Record<string, "ok" | "degraded" | "unhealthy">;
  contract_version: ContractVersion;
  status: "ok" | "degraded" | "unhealthy";
}

export interface RuntimeHostInfo {
  capabilities: RuntimeHostCapabilities;
  contract_version: ContractVersion;
  endpoints: Record<string, unknown>;
  health: RuntimeHostHealth;
  host_id: string;
  host_id_scope: "process" | "realm_instance";
  placement_labels?: Record<string, string>;
  policy_profile_summary?: string | null;
  process_name: string;
  process_version: string;
  realm: Record<string, unknown>;
}

export interface Schedule {
  commissioning_agent?: PrincipalRef | null;
  condition?: string | null;
  created_at_utc: string;
  deleted_at_utc?: string | null;
  description?: string | null;
  ended?: Record<string, unknown> | null;
  expires_at_utc?: string | null;
  labels?: Record<string, string>;
  misfire_policy: Record<string, unknown>;
  missing_target_policy: "skip" | "mark_misfired";
  name?: string | null;
  next_occurrence_ordinal: number;
  overdue?: "each" | "latest_only" | string | null;
  overlap_policy: "allow_concurrent" | "skip_if_running";
  phase: "active" | "paused" | "deleted";
  planning_cursor_utc?: string | null;
  planning_horizon_days: number;
  planning_horizon_occurrences: number;
  read_at_wake?: Record<string, unknown>[];
  revision: number;
  schedule_id: string;
  successor?: string | null;
  superseded_ack_ids?: string[];
  target: Record<string, unknown>;
  trigger: Record<string, unknown>;
  updated_at_utc: string;
}

export interface ScheduleToolCallParams {
  arguments?: unknown;
  name: string;
}

export interface ScheduleToolsResult {
  tools: unknown[];
}

export interface SessionForkResult {
  cache_inheritance: Record<string, unknown>;
  message_count: number;
  reactivated_instruction_count?: number;
  session_id: string;
  session_ref?: string | null;
  source_session_id: string;
}

export interface SessionPeerResponseTerminalParams {
  display_name?: PeerName | null;
  peer_id: PeerId;
  request_id: string;
  result: unknown;
  session_id: string;
  status: "completed" | "failed" | "cancelled";
}

export interface SystemPromptUpdateResult {
  commit?: Record<string, unknown> | null;
  key: SystemPromptKey;
  message_index: number;
  session_id: string;
  status: "applied" | "duplicate";
  transcript_revision: string;
  version: SystemPromptVersion;
}

export interface SessionTranscriptRewriteResult {
  commit: Record<string, unknown>;
  message_count: number;
  parent_revision: string;
  revision: string;
  session_id: string;
}

export interface UpdateSystemPromptParams {
  actor?: string | null;
  content: string;
  expected_parent_revision?: string | null;
  expected_version?: SystemPromptVersion | null;
  key: SystemPromptKey;
  session_id: string;
  target_message_index?: number | null;
}

export interface WireProvisionApiKeyResult {
  auth_binding: WireAuthBindingRef;
  auth_mode: string;
  binding_id: string;
  has_api_key: boolean;
  profile_id: string;
  provider: string;
  realm_id: string;
  scopes: string[];
}

export interface WireSessionTranscriptRevision {
  has_more: boolean;
  head_revision: string;
  limit?: number | null;
  message_count: number;
  messages: Record<string, unknown>[];
  offset: number;
  revision: string;
  session_id: string;
  session_ref?: string | null;
}

export interface WireSessionTranscriptRevisionList {
  entries: Record<string, unknown>[];
  head_revision: string;
}

export interface WireToolGrant {
  ended_at_ms?: number | null;
  expires_at_ms: number;
  grant_id: string;
  issued_at_ms: number;
  issuer: WireToolGrantIssuer;
  reason?: string | null;
  scope?: WireToolGrantScope;
  status: WireToolGrantStatus;
  subject: WireToolGrantSubject;
  target: WireToolGrantTarget;
}

export interface WireUnreadableToolGrant {
  detail: string;
  grant_id: string;
}

export interface WireToolGrantAuditRow {
  at_ms: number;
  event: WireToolGrantAuditEvent;
  sequence: number;
}

export interface WireUnreadableToolGrantAuditRow {
  detail: string;
  sequence: number;
}

export interface WireToolGrantGateEntries {
  families?: string[];
  mcp_servers?: string[];
  tools?: string[];
  unconfigured_mcp_servers?: boolean;
}

export interface WireToolGrantGateView {
  gated?: WireToolGrantGateEntries;
  not_mounted?: WireToolGrantGateEntries;
}

export interface WireMemberToolGrantGate {
  next_build: WireToolGrantGateView;
  running?: WireToolGrantGateView | null;
}

export interface GrantToolParams {
  decision_ref?: string | null;
  duration_ms?: number | null;
  expires_at_ms?: number | null;
  reason?: string | null;
  scope?: ToolGrantScopeRequest | null;
  subject: ToolGrantSubjectRequest;
  target: ToolGrantTargetRequest;
}

export interface GrantToolResult {
  applies?: WireToolGrantApplies | null;
  grant: WireToolGrant;
}

export interface RevokeToolGrantParams {
  grant_id: string;
  reason?: string | null;
}

export interface RevokeToolGrantResult {
  changed: boolean;
  grant: WireToolGrant;
}

export interface ListToolGrantsParams {
  include_ended?: boolean;
  subject: ToolGrantSubjectRequest;
}

export interface ListToolGrantsResult {
  gate?: WireMemberToolGrantGate | null;
  grants: WireToolGrant[];
  unreadable?: WireUnreadableToolGrant[];
}

export interface ToolGrantAuditParams {
  after_sequence?: number | null;
  limit?: number | null;
  subject: ToolGrantSubjectRequest;
}

export interface ToolGrantAuditResult {
  next_sequence?: number | null;
  rows: WireToolGrantAuditRow[];
  unreadable?: WireUnreadableToolGrantAuditRow[];
}

export interface InstructionSetErrorData {
  instruction_set_code: InstructionSetErrorCode;
}

export interface WireInstructionSlotView {
  effect: InstructionEffect;
  revision: number;
}

export interface WireInstructionEffectiveSlot {
  effect: InstructionEffect;
  entry_sequence: number;
  kind: InstructionEntryKind;
  message_index: number;
  revision: number;
  run_id?: RunId | null;
}

export interface WireSessionInstructionSlot {
  effective?: WireInstructionEffectiveSlot | null;
  key: string;
  namespace: string;
  recorded?: WireInstructionSlotView | null;
  state: WireInstructionSlotState;
}

export interface SetSessionInstructionParams {
  body: string;
  content_sha256?: string | null;
  key: string;
  namespace: string;
  revision: number;
  session_id: string;
}

export interface RevokeSessionInstructionParams {
  key: string;
  namespace: string;
  revision: number;
  session_id: string;
}

export interface SessionInstructionStatusParams {
  session_id: string;
}

export interface SessionInstructionWriteResult {
  disposition: WireSessionInstructionDisposition;
  key: string;
  namespace: string;
  revision: number;
  session_id: string;
  target_generation: number;
}

export interface SessionInstructionStatusResult {
  entry_sequence: number;
  lowering?: WireInstructionLowering | null;
  owner: WireInstructionTargetOwner;
  session_id: string;
  slots: WireSessionInstructionSlot[];
  target_generation: number;
}

export interface WireInstructionRecord {
  body_bytes?: number | null;
  content_sha256?: string | null;
  effect: InstructionEffect;
  key: string;
  namespace: string;
  revision: number;
  target: WireInstructionTarget;
}

export interface WireMemberInstructionSlot {
  desired: WireInstructionSlotView;
  effective?: WireInstructionEffectiveSlot | null;
  key: string;
  namespace: string;
  recorded?: WireInstructionSlotView | null;
  state: WireInstructionSlotState;
}

export interface WireMemberInstructionDelivery {
  recorded_generation?: number | null;
  state: WireMemberInstructionDeliveryState;
}

export interface WireMemberInstructionStatus {
  agent_identity: string;
  delivery: WireMemberInstructionDelivery;
  effective_read: WireInstructionEffectiveRead;
  live_channel_open: boolean;
  profile: string;
  residency: WireInstructionResidency;
  slots: WireMemberInstructionSlot[];
}

export interface MobSetInstructionParams {
  body: string;
  content_sha256?: string | null;
  key: string;
  mob_id: string;
  namespace: string;
  revision: number;
  target: WireInstructionTarget;
}

export interface MobRevokeInstructionParams {
  key: string;
  mob_id: string;
  namespace: string;
  revision: number;
}

export interface MobInstructionStatusParams {
  agent_identity?: string | null;
  key?: string | null;
  limit?: number | null;
  mob_id: string;
  namespace?: string | null;
  offset?: number | null;
  profile?: string | null;
}

export interface MobInstructionWriteResult {
  disposition: WireMobInstructionDisposition;
  generation: number;
  key: string;
  matched_members: number;
  mob_id: string;
  namespace: string;
  revision: number;
}

export interface MobInstructionStatusResult {
  desired: WireInstructionRecord[];
  generation: number;
  members: WireMemberInstructionStatus[];
  mob_id: string;
  next_offset?: number | null;
}

export interface WireNoActionRecord {
  reason: string;
  run_id: string;
}

export interface SessionNoActionRecordParams {
  run_id?: string | null;
  session_id: string;
}

export interface SessionNoActionRecordResult {
  record?: WireNoActionRecord | null;
}

export interface WireSessionGuidance {
  content_sha256: string;
  guidance: string;
  reason?: WireGuidanceReason | null;
  road?: WireGuidanceRoad | null;
  status: WireGuidanceStatus;
  version: number;
}

export interface SessionGuidanceStatusParams {
  session_id: string;
}

export interface SessionGuidanceStatusResult {
  guidance: WireSessionGuidance[];
  session_id: string;
}

export interface WireCanonicalPart {
  count: number;
  index: number;
  part_digest: string;
}

export interface WirePresentationLink {
  reference: string;
  served_digest: string;
}

export interface WirePresentationRecord {
  at_ms: number;
  audience: WirePresentationAudience;
  channel_ref: string;
  link?: WirePresentationLink | null;
  max_part_bytes?: number | null;
  message_ref: string;
  parts_shown: WireCanonicalPart[];
  subject_digest: string;
}

export interface WireDecisionOutcome {
  evidence: WireDecisionEvidence;
  tier: WireDecisionTier;
}

export interface WireDecisionEffect {
  grant_id?: string | null;
}

export interface WireDecision {
  approver_id: string;
  created_at_ms: number;
  deadline_at_ms: number;
  decided_at_ms?: number | null;
  decision_id: string;
  effect?: WireDecisionEffect | null;
  ended_at_ms?: number | null;
  execution_refusal?: string | null;
  first_presented_to_approver_at_ms?: number | null;
  kind: string;
  notice: WireDecisionNoticeState;
  operation_id: string;
  outcome?: WireDecisionOutcome | null;
  permit_issued: boolean;
  phase: WireDecisionPhase;
  presentations?: WirePresentationRecord[];
  renderer: string;
  request?: unknown;
  request_digest: string;
  requester: string;
  reviewer?: string | null;
  revision: number;
  stage: WireDecisionStage;
  subject_digest: string;
  subject_key: string;
}

export interface WireUnreadableDecision {
  decision_id: string;
  detail: string;
}

export interface DecisionPresentationRequest {
  at_ms: number;
  audience: DecisionAudienceRequest;
  channel_ref: string;
  link?: WirePresentationLink | null;
  max_part_bytes?: number | null;
  message_ref: string;
  parts_shown: WireCanonicalPart[];
  subject_digest: string;
}

export interface DecisionListParams {
  after?: string | null;
  approver_id?: string | null;
  kind?: string | null;
  limit?: number | null;
  phase?: WireDecisionPhase | null;
  requester?: string | null;
}

export interface DecisionListResult {
  decisions: WireDecision[];
  next_after?: string | null;
  unreadable?: WireUnreadableDecision[];
}

export interface DecisionGetParams {
  decision_id: string;
  include_request?: boolean;
}

export interface DecisionResult {
  decision: WireDecision;
}

export interface DecisionRenderingParams {
  decision_id: string;
  max_part_bytes?: number | null;
}

export interface DecisionRenderingResult {
  decision_id: string;
  max_part_bytes?: number | null;
  parts: WireCanonicalPart[];
  renderer: string;
  rendering: string;
  subject_digest: string;
}

export interface DecisionPresentParams {
  decision_id: string;
  presentation: DecisionPresentationRequest;
}

export interface DecisionWithdrawParams {
  decision_id: string;
}

export interface WireDecisionNoticePresentation {
  parts: WireCanonicalPart[];
  renderer: string;
  rendering: string;
  subject_digest: string;
}

export interface WireDecisionNotice {
  approver_id: string;
  decision_id: string;
  event: WireDecisionNoticeEvent;
  kind: string;
  notice_id: string;
  phase: WireDecisionPhase;
  presentation?: WireDecisionNoticePresentation | null;
  requester: string;
}

export interface RequestToolGrantParams {
  duration_ms: number;
  reason?: string | null;
  scope?: ToolGrantScopeRequest | null;
  subject: ToolGrantSubjectRequest;
  target: ToolGrantTargetRequest;
}

export interface RequestToolGrantResult {
  decision: WireDecision;
  grant: WireToolGrant;
}

export interface CallbackToolExecutionFast {
  mode: "fast";
}

export interface CallbackToolExecutionDetached {
  credential_scopes?: string[];
  idempotency_scope: JobIdempotencyScope;
  mode: "detached";
  restart_class: JobRestartClass;
  runner: JobRunner;
  submission_timeout_ms: number;
}

export type CallbackToolExecution = CallbackToolExecutionFast | CallbackToolExecutionDetached;

export interface JobDeliveryKindRecord {
  kind: "record";
}

export interface JobDeliveryKindNotification {
  kind: "notification";
}

export interface JobDeliveryKindEvent {
  handling_mode: WireHandlingMode;
  kind: "event";
}

export type JobDeliveryKind = JobDeliveryKindRecord | JobDeliveryKindNotification | JobDeliveryKindEvent;

export interface JobHealthCoverageComplete {
  kind: "complete";
}

export interface JobHealthCoverageTruncated {
  kind: "truncated";
  limit: number;
  scanned: number;
}

export type JobHealthCoverage = JobHealthCoverageComplete | JobHealthCoverageTruncated;

export type JobHealthStatus = "ok" | "degraded" | "unreadable";

export type JobIdempotencyScope = "tool_call" | "interaction_and_arguments" | "host_semantic_key";

export type JobPhase = "unsubmitted" | "queued" | "claimed" | "running" | "waiting_external" | "loss_observed" | "retry_scheduled" | "succeeded" | "failed" | "cancelled" | "worker_lost" | "needs_attention";

export type JobRestartClass = "adoptable" | "checkpoint_resumable" | "replayable" | "non_resumable";

export interface JobTerminalResultSucceeded {
  kind: "succeeded";
  result_ref?: string | null;
}

export interface JobTerminalResultFailed {
  code: string;
  detail_ref?: string | null;
  kind: "failed";
}

export interface JobTerminalResultCancelled {
  kind: "cancelled";
}

export interface JobTerminalResultWorkerLost {
  kind: "worker_lost";
}

export interface JobTerminalResultNeedsAttention {
  kind: "needs_attention";
  reason: string;
}

export type JobTerminalResult = JobTerminalResultSucceeded | JobTerminalResultFailed | JobTerminalResultCancelled | JobTerminalResultWorkerLost | JobTerminalResultNeedsAttention;

export type MonitorOutputProtocol = "framed_jsonl" | "lines";

export type WireHandlingMode = "queue" | "steer";

export interface JobArtifactRef {
  reference: string;
}

export interface JobAttemptAuthority {
  attempt_id: string;
  fence: number;
  job_id: string;
}

export interface JobHealthSummary {
  awaiting_members: number;
  coverage: JobHealthCoverage;
  needs_attention: number;
  pending_outbox_jobs: number;
  queued: number;
  running: number;
  runtime_inbox_backlog: number;
  stale_leases: number;
  status: JobHealthStatus;
}

export interface JobProgress {
  cursor: number;
  detail: string;
}

export interface JobRunner {
  name: string;
  version: string;
}

export interface JobSummary {
  attempt_count: number;
  cancel_requested: boolean;
  delivery_backlog: number;
  job_id: string;
  phase: JobPhase;
  progress?: JobProgress | null;
  restart_class: JobRestartClass;
  runner: JobRunner;
  subscription_count: number;
  terminal_result?: JobTerminalResult | null;
}

export interface JobsArtifactsParams {
  job_id: string;
}

export interface JobsArtifactsResult {
  artifacts: JobArtifactRef[];
  job_id: string;
}

export interface JobsCancelParams {
  job_id: string;
}

export interface JobsCancelResult {
  job: JobSummary;
}

export interface JobsGetParams {
  job_id: string;
}

export interface JobsGetResult {
  job: JobSummary;
}

export interface JobsHealthResult {
  detached_jobs: JobHealthSummary;
}

export interface JobsListParams {
  limit?: number | null;
  session_id?: string | null;
}

export interface JobsListResult {
  jobs: JobSummary[];
}

export interface JobsProgressParams {
  job_id: string;
}

export interface JobsProgressResult {
  job_id: string;
  phase: JobPhase;
  progress?: JobProgress | null;
}

export interface JobsResultParams {
  job_id: string;
}

export interface JobsResultResult {
  job_id: string;
  phase: JobPhase;
  result?: JobTerminalResult | null;
}

export interface JobsRetryParams {
  job_id: string;
  retry_due_at_ms: number;
}

export interface JobsRetryResult {
  job: JobSummary;
}

export interface JobsSubscribeParams {
  delivery: JobDeliveryKind;
  job_id: string;
  session_id: string;
  subscription_id: string;
}

export interface JobsSubscribeResult {
  job: JobSummary;
}

export interface JobsUnsubscribeParams {
  job_id: string;
  subscription_id: string;
}

export interface JobsUnsubscribeResult {
  job: JobSummary;
}

export interface MetaJobCancelAckParams {
  acknowledged_at_ms: number;
  authority: JobAttemptAuthority;
}

export interface MetaJobCheckpointParams {
  authority: JobAttemptAuthority;
  checkpoint_ref: string;
  observed_at_ms: number;
}

export interface MetaJobCompleteParams {
  authority: JobAttemptAuthority;
  completed_at_ms: number;
  result_ref?: string | null;
}

export interface MetaJobFailParams {
  authority: JobAttemptAuthority;
  code: string;
  detail_ref?: string | null;
  failed_at_ms: number;
}

export interface MetaJobHeartbeatParams {
  authority: JobAttemptAuthority;
  heartbeat_at_ms: number;
  lease_expires_at_ms: number;
}

export interface MetaJobMutationResult {
  job: JobSummary;
}

export interface MetaJobProgressParams {
  authority: JobAttemptAuthority;
  cursor: number;
  detail: string;
  observed_at_ms: number;
}

export interface MonitorsStartParams {
  command: string;
  delivery: JobDeliveryKind;
  max_line_bytes?: number | null;
  max_notifications_per_window?: number | null;
  max_retained_diagnostic_bytes?: number | null;
  notification_window_ms?: number | null;
  protocol?: MonitorOutputProtocol;
  restart_class: JobRestartClass;
  session_id: string;
  submission_key: string;
  timeout_secs: number;
  working_dir?: string | null;
}

export interface MonitorsStartResult {
  job: JobSummary;
}

export interface MobWireParams {
  member: string;
  mob_id: string;
  peer: { local: string } | { external: WireTrustedPeerSpec };
}

export interface MobUnwireParams {
  member: string;
  mob_id: string;
  peer: { local: string } | { external: WireTrustedPeerSpec };
}

export interface MobIdParams {
  mob_id: string;
}

export interface MobMemberParams {
  agent_identity: string;
  mob_id: string;
}

export interface MobCreateParams {
  definition: MobDefinitionInput;
}

export interface MobCreateResult {
  claim_token: string;
  mob_id: string;
}

export interface WireQuarantinedMob {
  attempts?: number;
  class: WireMobQuarantineClass;
  code?: "SESSION_NOT_FOUND" | "SCHEDULE_NOT_FOUND" | "SESSION_BUSY" | "SESSION_NOT_RUNNING" | "REQUEST_CANCELLED" | "PROVIDER_ERROR" | "BUDGET_EXHAUSTED" | "HOOK_DENIED" | "AGENT_ERROR" | "CAPABILITY_UNAVAILABLE" | "SKILL_NOT_FOUND" | "SKILL_RESOLUTION_FAILED" | "INVALID_PARAMS" | "INTERNAL_ERROR" | "DUPLICATE_INPUT" | "SUPERVISOR_ROTATION_INCOMPLETE" | "SCOPE_DENIED" | "HOST_UNAVAILABLE" | "STALE_CURSOR" | "STALE_FENCE" | "MEMBER_RELOAD_REQUIRED" | "INPUT_REFUSED" | "INPUT_NOT_READY" | "SESSION_RUNTIME_UNAVAILABLE" | "APPROVAL_STORE_UNAVAILABLE" | "APPROVAL_CONFLICT" | "APPROVAL_COMMIT_UNKNOWN" | "STALE_DELIVERY_SCOPE" | "FORK_INSTRUCTION_REFUSED" | "ADMISSION_IN_PROGRESS" | "ADMISSION_FENCE_UNAVAILABLE" | null;
  message: string;
  mob_id: string;
  retryable: boolean;
  retrying?: boolean;
  structured_data?: unknown;
}

export interface MobListResult {
  mobs: Record<string, unknown>[];
  quarantined?: WireQuarantinedMob[];
}

export interface WireMobLifecycleFailure {
  cause: MobSpawnManyFailureCause;
  code?: "SESSION_NOT_FOUND" | "SCHEDULE_NOT_FOUND" | "SESSION_BUSY" | "SESSION_NOT_RUNNING" | "REQUEST_CANCELLED" | "PROVIDER_ERROR" | "BUDGET_EXHAUSTED" | "HOOK_DENIED" | "AGENT_ERROR" | "CAPABILITY_UNAVAILABLE" | "SKILL_NOT_FOUND" | "SKILL_RESOLUTION_FAILED" | "INVALID_PARAMS" | "INTERNAL_ERROR" | "DUPLICATE_INPUT" | "SUPERVISOR_ROTATION_INCOMPLETE" | "SCOPE_DENIED" | "HOST_UNAVAILABLE" | "STALE_CURSOR" | "STALE_FENCE" | "MEMBER_RELOAD_REQUIRED" | "INPUT_REFUSED" | "INPUT_NOT_READY" | "SESSION_RUNTIME_UNAVAILABLE" | "APPROVAL_STORE_UNAVAILABLE" | "APPROVAL_CONFLICT" | "APPROVAL_COMMIT_UNKNOWN" | "STALE_DELIVERY_SCOPE" | "FORK_INSTRUCTION_REFUSED" | "ADMISSION_IN_PROGRESS" | "ADMISSION_FENCE_UNAVAILABLE" | null;
  message: string;
  structured_data?: unknown;
}

export interface MobStatusResult {
  failure?: WireMobLifecycleFailure | null;
  mob_id: string;
  status: "Creating" | "Running" | "Stopped" | "Completed" | "Destroyed";
}

export interface MobLifecycleParams {
  action: "stop" | "resume" | "complete" | "reset" | "destroy";
  mob_id: string;
}

export interface WireMobDestroyMemberRefusal {
  member: string;
  refusal: WireMemberReloadRefusal;
}

export interface WireMobDestroyReport {
  errors?: string[];
  events_cleared?: boolean;
  force_destroyed_members?: string[];
  member_reload_refusals?: WireMobDestroyMemberRefusal[];
  metadata_scrubbed?: boolean;
  namespace_cleaned?: boolean;
  orphaned_remote_members?: string[];
  reloaded_members?: string[];
  remote_cleanup_deadline_exceeded?: boolean;
}

export interface WireMobDestroyIncompleteData {
  code: string;
  destroy_report: WireMobDestroyReport;
  retryable: boolean;
}

export interface MobLifecycleResult {
  action: "stop" | "resume" | "complete" | "reset" | "destroy";
  destroy_report?: WireMobDestroyReport | null;
  mob_id: string;
  ok: boolean;
  stop_report?: unknown;
}

export interface MobSpawnParams {
  additional_instructions?: string[] | null;
  agent_identity: string;
  auth_binding?: WireAuthBindingRef | null;
  auto_wire_parent?: boolean | null;
  backend?: WireMobBackendKind | null;
  binding?: WireRuntimeBinding | null;
  context?: unknown;
  inherited_tool_filter?: WireToolFilter | null;
  initial_message?: WireContentInput | null;
  kickoff_notices?: WireMobKickoffNotices | null;
  labels?: Record<string, string> | null;
  launch_mode?: WireMemberLaunchMode | null;
  mob_id: string;
  model_override?: string | null;
  override_profile?: WireMobProfile | null;
  placement?: string | null;
  profile: string;
  runtime_mode?: WireMobRuntimeMode | null;
  shell_env?: Record<string, string> | null;
  tool_access_policy?: WireToolAccessPolicy | null;
}

export interface MobSpawnResult {
  agent_identity: string;
  member_ref: WireMemberRef;
  mob_id: string;
}

export interface MobSpawnSpecParams {
  additional_instructions?: string[] | null;
  agent_identity: string;
  auth_binding?: WireAuthBindingRef | null;
  backend?: WireMobBackendKind | null;
  context?: unknown;
  initial_message?: WireContentInput | null;
  kickoff_notices?: WireMobKickoffNotices | null;
  labels?: Record<string, string> | null;
  model_override?: string | null;
  placement?: WireHostRef | null;
  profile: string;
  runtime_mode?: WireMobRuntimeMode | null;
}

export interface MobSpawnManyParams {
  mob_id: string;
  specs: MobSpawnSpecParams[];
}

export interface MobSpawnManyResult {
  results: MobSpawnManyResultEntry[];
}

export interface MobSpawnManyResultEntry {
  result: MobSpawnManyResultPayload;
  status: MobSpawnManyResultStatus;
}

export interface MobSpawnManySpawnedResult {
  agent_identity: string;
  member_ref: WireMemberRef;
}

export interface MobSpawnManyFailedResult {
  cause: MobSpawnManyFailureCause;
  code?: unknown | null;
  message: string;
  structured_data?: unknown;
}

export interface MobSpawnReceiptWire {
  agent_identity: string;
  member_ref: WireMemberRef;
}

export interface MobMemberListEntryWire {
  agent_identity: string;
  error?: string | null;
  is_final: boolean;
  labels?: Record<string, string>;
  member_ref: WireMemberRef;
  role: string;
  runtime_mode: WireMobRuntimeMode;
  status: WireMobMemberStatus;
  wired_to?: string[];
}

export interface WireMemberProgressSnapshot {
  health: "healthy" | "degraded" | "wedged" | "unknown";
  in_flight_work: number;
  last_progress_at_ms: number;
  last_progress_event: "execution_advanced" | "became_idle" | "unchanged";
  run_state: "idle" | "run_open" | "unknown";
}

export interface WireMemberCustodyDeferral {
  cause: WireMemberCustodyDeferralCause;
  restore: WireMemberCustodyRestore;
}

export interface WireGrantGatedTools {
  families?: string[];
  mcp_servers?: string[];
  tools?: string[];
  unconfigured_mcp_servers?: boolean;
}

export interface WireMobToolConfig {
  builtins?: boolean;
  comms?: boolean;
  deny?: string[];
  grant_gated?: WireGrantGatedTools;
  image_generation?: boolean;
  mcp?: string[];
  memory?: boolean;
  mob?: boolean;
  placed_work_orders?: boolean;
  read_only?: boolean;
  schedule?: boolean;
  shell?: boolean;
  web_search?: boolean | null;
  workgraph?: boolean;
}

export interface WireMobProfile {
  auto_compact_threshold?: number | null;
  backend?: WireMobBackendKind | null;
  durable?: boolean;
  external_addressable?: boolean;
  image_generation_provider?: Provider | null;
  max_inline_peer_notifications?: number | null;
  model: string;
  model_fallback?: ModelFallbackConfig | null;
  output_schema?: unknown;
  peer_description?: string;
  provider?: Provider | null;
  provider_params?: WireProviderParamsOverride | null;
  resume_overrides?: WireMobResumeOverrideField[];
  runtime_mode?: WireMobRuntimeMode;
  self_hosted_server_id?: string | null;
  skills?: string[];
  tools?: WireMobToolConfig;
}

export interface WireMobRun {
  flow_id: string;
  mob_id: string;
  run_id: string;
  status: WireMobRunStatus;
}

export interface WireMobRunMemberAccounting {
  agent_identity: string;
  message_count?: number | null;
  model?: string | null;
  provider?: Provider | null;
  role: string;
  session_id?: string | null;
  usage?: WireUsage | null;
  usage_unavailable?: string | null;
}

export interface WireMobRunAccounting {
  attribution: WireMobRunUsageAttribution;
  member_session_ids?: string[];
  members?: WireMobRunMemberAccounting[];
  members_usage_unavailable?: number;
  unpriced_reason: string;
  usage_total: WireUsage;
}

export interface WireMobRunResultEnvelope {
  accounting?: WireMobRunAccounting | null;
  flow_id: string;
  mob_id: string;
  outputs?: Record<string, unknown>;
  result?: unknown;
  run_id: string;
  status: WireMobRunStatus;
}

export interface WireWorkGraphFlowWorkRef {
  item_id: string;
  namespace: string;
  realm_id: string;
}

export interface WireWorkGraphFlowExecutionBinding {
  binding_id: string;
  binding_revision: number;
  created_at: string;
  evidence_id: string;
  flow_config_digest: string;
  flow_id: string;
  lifecycle_phase: WireWorkExecutionLifecyclePhase;
  mob_id: string;
  run_id: string;
  supersedes?: string | null;
  work_ref: WireWorkGraphFlowWorkRef;
}

export interface WirePeerConnectivitySnapshot {
  reachable_peer_count: number;
  unknown_peer_count: number;
  unreachable_peers?: WireUnreachablePeer[];
}

export interface WireUnreachablePeer {
  peer: string;
  reason?: string | null;
}

export interface WireMobError {
  code: MobSpawnManyFailureCause;
  message: string;
}

export interface MobEnsureMemberParams {
  mob_id: string;
  spec: MobMemberSpecWire;
}

export interface MobEnsureMemberResult {
  outcome: { spawned: MobSpawnReceiptWire } | { existed: MobMemberListEntryWire };
}

export interface MobReconcileParams {
  desired?: MobMemberSpecWire[];
  mob_id: string;
  options?: MobReconcileOptionsWire;
}

export interface MobReconcileResult {
  report: MobReconcileReportWire;
}

export interface MobListMembersMatchingParams {
  filter?: Record<string, unknown>;
  mob_id: string;
}

export interface MobListMembersMatchingResult {
  members?: unknown[];
}

export interface MobReportingMember {
  agent_identity: string;
  mob_id: string;
}

export interface MobRetireResult {
  retired: boolean;
}

export interface MobRetireMemberResult {
  reporting_members?: MobReportingMember[];
  retired: boolean;
}

export interface MobReleaseMemberParams {
  agent_identity: string;
  expected_session_id?: string | null;
  mob_id: string;
}

export interface MobKeepNotRecorded {
  reason: MobKeepNotRecordedReason;
}

export interface MobReleaseMemberResult {
  agent_identity: string;
  keep_not_recorded?: MobKeepNotRecorded | null;
  mob_id: string;
  mob_kept?: boolean;
  release: MobReleaseOutcome;
  reporting_members?: MobReportingMember[];
  session_id?: string | null;
}

export interface MobRespawnParams {
  agent_identity: string;
  initial_message?: WireContentInput | null;
  mob_id: string;
}

export interface MobRespawnResult {
  failed_peer_ids?: string[];
  receipt: Record<string, unknown>;
  status: "completed" | "topology_restore_failed";
}

export interface MobWireResult {
  wired: boolean;
}

export interface MobWireMembersBatchEdge {
  a: string;
  b: string;
}

export interface MobWireMembersBatchParams {
  edges: MobWireMembersBatchEdge[];
  mob_id: string;
}

export interface MobWireMembersBatchResult {
  already_wired: MobWireMembersBatchEdge[];
  requested: number;
  wired: MobWireMembersBatchEdge[];
}

export interface MobUnwireResult {
  unwired: boolean;
}

export interface MobMembersResult {
  members: MobMemberListEntryWire[];
  mob_id: string;
}

export interface MobMemberToolDeclarationParams {
  agent_identity: string;
  mob_id: string;
}

export interface MobMemberToolDeclarationResult {
  agent_identity: string;
  convergence: WireIdentityConvergenceStatus;
  declaration: WireMemberToolDeclaration;
  desired_intent_revision: number;
  mob_id: string;
}

export interface MobApplyMemberToolDeclarationParams {
  agent_identity: string;
  convergence: WireIdentityConvergenceMode;
  declaration: WireMemberToolDeclaration;
  expected_intent_revision: number;
  mob_id: string;
  request_id: string;
}

export interface MobApplyMemberToolDeclarationResult {
  commit: WireMemberToolCommitOutcome;
  convergence: WireIdentityConvergenceStatus;
}

export interface MobAdoptMemberIdentityDeclarationParams {
  agent_identity: string;
  convergence: WireIdentityConvergenceMode;
  declaration_revision: number;
  declaration_scope: string;
  member: WireIdentityProfileMemberDeclaration;
  mob_id: string;
  owned_wiring: WireDesiredIdentityEdge[];
  precondition: WireIdentityAdoptionPrecondition;
  request_id: string;
  session: WireDesiredSessionTarget;
  wiring_custody?: "external_managed" | "identity_owned";
}

export interface MobAdoptMemberIdentityDeclarationResult {
  adoption: WireIdentityAdoptionOutcome;
  convergence: WireIdentityConvergenceStatus;
}

export interface MobResolveIdentityConvergenceBlockParams {
  agent_identity: string;
  convergence: WireIdentityConvergenceMode;
  expected_desired_revision: number;
  mob_id: string;
  observed_active_revision: number;
  request_id: string;
}

export interface MobResolveIdentityConvergenceBlockResult {
  convergence: WireIdentityConvergenceStatus;
  outcome: WireIdentityConvergenceResolutionOutcome;
}

export interface MobEventsParams {
  after_cursor?: number;
  limit?: number;
  mob_id: string;
  strict?: boolean;
}

export interface MobEventsResult {
  events: unknown[];
}

export interface MobMemberSendParams {
  agent_identity: string;
  content: WireContentInput;
  handling_mode?: WireHandlingMode;
  idempotency_key?: string | null;
  mob_id: string;
  render_metadata?: Record<string, unknown> | null;
}

export interface WireContinuationReceipt {
  committed_at_ms: number;
  delivery_id: string;
  status: WireContinuationStatus;
}

export interface WireMemberInputAdmission {
  input_id: string;
  session_id: string;
}

export interface MobMemberSendResult {
  admission?: WireMemberInputAdmission | null;
  agent_identity: string;
  continuation?: WireContinuationReceipt | null;
  handling_mode: WireHandlingMode;
  member_ref: WireMemberRef;
  mob_id: string;
}

export interface MobIngressInteractionParams {
  content: WireContentInput;
  handling_mode?: WireHandlingMode;
  mob_id: string;
  render_metadata?: Record<string, unknown> | null;
  spec: MobMemberSpecWire;
}

export interface MobIngressInteractionResult {
  agent_identity: string;
  delivery: MobMemberSendResult;
  ensure_outcome: { spawned: MobSpawnReceiptWire } | { existed: MobMemberListEntryWire };
  events_after_cursor: number;
  latest_event_cursor: number;
  member_ref: WireMemberRef;
  mob_id: string;
}

export interface MobAppendSystemContextParams {
  agent_identity: string;
  idempotency_key?: string | null;
  mob_id: string;
  source?: string | null;
  text: string;
}

export interface MobAppendSystemContextResult {
  agent_identity: string;
  mob_id: string;
  status: "applied" | "duplicate";
}

export interface MobFlowsResult {
  flows: string[];
  mob_id: string;
}

export interface MobRunParams {
  flow_id?: string | null;
  mob_id: string;
  params?: unknown;
  prompt?: string | null;
}

export interface MobFlowRunParams {
  flow_id: string;
  mob_id: string;
  params?: unknown;
}

export interface MobFlowRunResult {
  run_id: string;
}

export interface MobFlowStatusParams {
  mob_id: string;
  run_id: string;
}

export interface MobFlowStatusResult {
  execution_binding?: WireWorkGraphFlowExecutionBinding | null;
  run?: WireMobRun | null;
}

export interface MobRunResultParams {
  mob_id: string;
  run_id: string;
}

export interface MobRunResult {
  run?: WireMobRunResultEnvelope | null;
}

export interface MobFlowCancelParams {
  mob_id: string;
  run_id: string;
}

export interface MobFlowCancelResult {
  canceled: boolean;
}

export interface MobSpawnHelperParams {
  agent_identity?: string | null;
  auth_binding?: WireAuthBindingRef | null;
  backend?: WireMobBackendKind | null;
  max_text_bytes: number;
  mob_id: string;
  model_override?: string | null;
  prompt: string;
  result_label: string;
  role_name?: string | null;
  runtime_mode?: WireMobRuntimeMode | null;
}

export interface MobForkHelperParams {
  agent_identity?: string | null;
  auth_binding?: WireAuthBindingRef | null;
  backend?: WireMobBackendKind | null;
  fork_context?: unknown;
  max_text_bytes: number;
  mob_id: string;
  model_override?: string | null;
  prompt: string;
  result_label: string;
  role_name?: string | null;
  runtime_mode?: WireMobRuntimeMode | null;
  source_member_id: string;
}

export interface MobHelperResult {
  agent_identity: string;
  bounded_result: Record<string, unknown>;
  member_ref: WireMemberRef;
  output: string;
  retirement_error?: string | null;
  session_id: string;
  tokens_used: number;
  tool_calls: number;
  turns: number;
  usage: Record<string, unknown>;
}

export interface MobForkMemberParams {
  agent_identity: string;
  message_index?: number | null;
  mob_id: string;
  profile?: string | null;
  runtime_mode?: WireMobRuntimeMode | null;
  source_member_id: string;
}

export interface MobForkMemberResult {
  agent_identity: string;
  member_ref: WireMemberRef;
  message_count: number;
  session_id: string;
  source_session_id: string;
}

export interface MobForceCancelResult {
  cancelled: boolean;
}

export interface MobTurnStartParams {
  additional_instructions?: string[] | null;
  agent_identity: string;
  auth_binding?: Record<string, unknown> | null;
  injected_context?: WireContentInput[] | null;
  keep_alive?: boolean | null;
  max_tokens?: number | null;
  mob_id: string;
  model?: string | null;
  output_schema?: unknown;
  prompt: WireContentInput;
  provider?: string | null;
  provider_params?: Record<string, unknown> | null;
  reasoning_effort?: Record<string, unknown> | null;
  self_hosted_server_id?: string | null;
  session_events?: boolean | null;
  skill_refs?: SkillKey[] | null;
  structured_output_retries?: number | null;
  system_prompt?: string | null;
  transient_turn_context?: string | null;
  turn_tool_overlay?: PublicTurnToolOverlay | null;
}

export interface MobMemberStatusResult {
  activity?: Record<string, unknown> | null;
  comms_reachability?: WireReachability | null;
  control_reachability?: WireReachability | null;
  current_session_id?: string | null;
  custody_deferred?: WireMemberCustodyDeferral | null;
  detached_jobs?: Record<string, unknown> | null;
  error?: string | null;
  external_member?: unknown;
  freshness_reason?: string | null;
  is_final: boolean;
  kickoff?: unknown;
  last_seen_ms?: number | null;
  lifecycle_capabilities?: WireMemberLifecycleCapabilities | null;
  member_ref: WireMemberRef;
  non_portable_disabled?: WireNonPortableResourceKind[] | null;
  output_preview?: string | null;
  peer_connectivity?: WirePeerConnectivity | null;
  placement?: WireHostRef | null;
  preview_unavailable?: WireMemberPreviewUnavailable | null;
  progress?: WireMemberProgressSnapshot | null;
  registration_refusal?: WireMemberRegistrationHookCall | null;
  resolved_capabilities?: WireResolvedModelCapabilities | null;
  status: WireMobMemberStatus;
  tokens_used: number;
}

export interface MobMemberInboxParams {
  agent_identity: string;
  ended_tail?: number | null;
  mob_id: string;
}

export interface MobMemberInboxResult {
  agent_identity: string;
  completeness: WireMemberInboxCompleteness;
  delivered: WireMemberInboxDeliveredPart;
  ended: WireMemberInboxInputsPart;
  mob_id: string;
  queued: WireMemberInboxQueuedPart;
  running: WireMemberInboxInputsPart;
  senders?: WireMemberInboxSenderCounts[] | null;
  waiting: WireMemberInboxInputsPart;
}

export interface MobSnapshotResult {
  members: MobMemberListEntryWire[];
  mob_id: string;
  status: "Creating" | "Running" | "Stopped" | "Completed" | "Destroyed";
}

export interface MobDestroyResult {
  destroy_report: WireMobDestroyReport;
  mob_id: string;
  ok: boolean;
}

export interface SupervisorRotationReportWire {
  current_epoch: number;
  previous_epoch: number;
  public_peer_id: string;
}

export interface MobRotateSupervisorResult {
  mob_id: string;
  ok: boolean;
  report: SupervisorRotationReportWire;
}

export interface MobRestoreRetryResult {
  mob_id: string;
  outcome: WireMobRestoreRetryOutcome;
}

export interface MobStandingResult {
  causes?: WireMobUnknownCause[];
  composed?: WireMobStandingComposed | null;
  counts?: WireMobStandingCounts | null;
  mob_id: string;
  reason?: WireMobStandingReason | null;
  standing: WireMobStanding;
}

export interface WireMobStandingCounts {
  foreground_owners: number;
  parked_admission: number;
  roster_transitions: number;
  runs: number;
}

export interface WireMobStandingComposed {
  own_causes?: WireMobUnknownCause[];
  own_standing: WireMobStanding;
}

export interface MobClaimCallbackRouteParams {
  claim_token: string;
  mob_id: string;
}

export interface MobClaimCallbackRouteResult {
  mob_id: string;
}

export interface MobSubmitWorkParams {
  content: WireContentInput;
  injected_context?: WireContentInput[] | null;
  member_ref: WireMemberRef;
  objective_id?: string | null;
  origin?: "external" | "internal";
  transient_turn_context?: string | null;
  work_ref?: string | null;
}

export interface MobSubmitWorkResult {
  member_ref: WireMemberRef;
  mob_id: string;
  objective_id?: string | null;
  work_ref: string;
}

export interface MobConcludeObjectiveParams {
  member_ref: WireMemberRef;
  objective_id: string;
  outcome: string;
}

export interface MobConcludeObjectiveResult {
  concluded: boolean;
  member_ref: WireMemberRef;
  objective_id: string;
}

export interface MobCancelWorkParams {
  mob_id: string;
  work_ref: string;
}

export interface MobCancelWorkResult {
  mob_id: string;
  ok: boolean;
}

export interface MobCancelAllWorkParams {
  member_ref: WireMemberRef;
}

export interface MobCancelAllWorkResult {
  mob_id: string;
  ok: boolean;
}

export interface MobWaitParams {
  member_ids?: string[] | null;
  mob_id: string;
  timeout_ms?: number | null;
}

export interface MobWaitMembersResult {
  members: unknown[];
}

export interface MobProfileCreateParams {
  name: string;
  profile: MobProfileInput;
}

export interface MobProfileNameParams {
  name: string;
}

export interface MobProfileLookupResult {
  created_at?: string | null;
  name: string;
  not_found?: boolean;
  profile?: WireMobProfile | null;
  revision?: number | null;
  updated_at?: string | null;
}

export interface MobProfileListResult {
  profiles: MobProfileLookupResult[];
}

export interface MobProfileUpdateParams {
  expected_revision: number;
  name: string;
  profile: MobProfileInput;
}

export interface MobProfileDeleteParams {
  expected_revision: number;
  name: string;
}

export interface MobProfileDeleteResult {
  deleted_revision: number;
  name: string;
}

export interface MobStreamOpenParams {
  agent_identity?: string | null;
  cursor?: MobStreamCursor | null;
  mob_id: string;
}

export interface MobStreamOpenResult {
  opened: boolean;
  stream_id: string;
}

export interface MobStreamCloseParams {
  stream_id: string;
}

export interface MobStreamCloseResult {
  already_closed: boolean;
  closed: boolean;
  stream_id: string;
}

export interface MobGrantScopesParams {
  expires_at_ms?: number | null;
  mob_id: string;
  principal: string;
  scopes: WireControlScope[];
}

export interface MobGrantScopesResult {
  record: WireGrantRecord;
}

export interface MobRevokeScopesParams {
  mob_id: string;
  principal: string;
  scopes?: WireControlScope[] | null;
}

export interface MobRevokeScopesResult {
  removed: boolean;
}

export interface MobGrantsResult {
  grants: WireGrantRecord[];
}

export interface MobMemberHistoryParams {
  agent_identity: string;
  from_index?: number | null;
  limit?: number | null;
  mob_id: string;
}

export interface MobMemberHistoryResult {
  generation: number;
  page: WireMemberHistoryPageBody;
  placement?: WireHostRef | null;
  provenance: WireProjectionProvenance;
}

export interface MobMemberJobParams {
  job_id: string;
  member_ref: WireMemberRef;
}

export interface MobMemberJobResult {
  cancel_cause?: WireJobCancelCause | null;
  job: JobSummary;
}

export interface WireMemberHistoryPageBody {
  complete: boolean;
  from_index: number;
  message_count: number;
  messages: WireHistoryRow[];
  next_index?: number | null;
}

export interface MobHostsResult {
  hosts: MobHostStatus[];
}

export interface MobHostStatus {
  authority_epoch?: number | null;
  bind_phase: WireHostBindPhase;
  capabilities?: WireHostCapabilityFlags | null;
  control_reachability?: WireReachability | null;
  endpoint?: string | null;
  freshness_reason?: string | null;
  host_id: WireHostRef;
  last_seen_ms?: number | null;
  materialized_member_count: number;
}

export interface WireHostCapabilityFlags {
  approval_forwarding: boolean;
  autonomous_members: boolean;
  durable_sessions: boolean;
  engine_version: string;
  hard_cancel_member: boolean;
  live_endpoint?: string | null;
  mcp: boolean;
  member_work_orders?: boolean;
  memory_store: boolean;
  protocol_max: number;
  protocol_min: number;
  resolvable_providers?: string[];
  tracked_input_cancel?: boolean;
}

export interface MobRouteInstallsResult {
  complete: boolean;
  outstanding: WireRouteInstallObligation[];
  outstanding_external?: WireExternalRouteInstallObligation[];
}

export interface WireRouteInstallObligation {
  edge_a: string;
  edge_b: string;
  host: WireHostRef;
}

export interface WireExternalRouteInstallObligation {
  host: WireHostRef;
  local: string;
  peer_id: string;
  peer_name: string;
}

export interface MobBindHostParams {
  descriptor: WireHostBindingDescriptor;
  mob_id: string;
}

export interface MobBindHostResult {
  authority_epoch: number;
  capabilities: WireHostCapabilityFlags;
  host_id: WireHostRef;
}

export interface MobRevokeHostParams {
  host_id: WireHostRef;
  mob_id: string;
}

export interface MobRevokeHostResult {
  host_id: WireHostRef;
  released_members: string[];
}

export interface MobHardCancelParams {
  agent_identity: string;
  mob_id: string;
  reason: string;
}

export interface MobHardCancelResult {
  cancelled: boolean;
}

export interface MobStopMemberRunParams {
  agent_identity: string;
  mob_id: string;
  reason: string;
  run_id: string;
}

export interface MobStopMemberRunResult {
  agent_identity: string;
  mob_id: string;
  receipt: WireRunStopReceipt;
}

export interface MobCompactMemberParams {
  agent_identity: string;
  mob_id: string;
}

export interface MobCompactMemberResult {
  agent_identity: string;
  mob_id: string;
  outcome: WireCompactionRequestOutcome;
}

export interface MobMemberLiveOpenParams {
  agent_identity: string;
  execution_identity?: Record<string, unknown> | null;
  mob_id: string;
  transport?: LiveOpenTransport | null;
  turning_mode?: RealtimeTurningMode | null;
}

export interface MobMemberLiveChannelParams {
  agent_identity: string;
  channel_id: string;
  mob_id: string;
}

export interface MobMemberLiveStatusParams {
  agent_identity: string;
  channel_id?: string | null;
  mob_id: string;
}

export interface MobMemberLiveControlParams {
  agent_identity: string;
  channel_id: string;
  mob_id: string;
  verb: BridgeLiveControlVerb;
}

export interface AuthBindingRef {
  binding: BindingId;
  origin?: unknown;
  profile?: ProfileId | null;
  realm: RealmId;
}

export interface ModelFallbackConfig {
  chain?: ModelFallbackTarget[];
  enabled?: boolean | null;
  policy?: ModelFallbackPolicy;
}

export interface ModelFallbackPolicy {
  cross_provider?: boolean;
  min_context_headroom?: number;
  require_tool_parity?: boolean;
  trigger_after_attempts?: number;
  triggers?: ModelFallbackTrigger[];
}

export interface ModelFallbackTarget {
  auth_binding?: AuthBindingRef | null;
  model: string;
  provider?: Provider | null;
}

export interface WireMobRuntimeConfig {
  model_fallback?: ModelFallbackConfig | null;
}

export interface PublicTurnToolOverlay {
  allowed_tools?: ToolName[] | null;
  blocked_tools?: ToolName[] | null;
  tool_choice_plan?: ToolChoice[];
}

export interface MobDefinitionInput {
  backend?: MobBackendConfigInput;
  event_router?: MobEventRouterConfigInput | null;
  flows?: Record<string, MobFlowSpecInput>;
  id: string;
  image_generation_provider?: Provider | null;
  limits?: MobLimitsSpecInput | null;
  models?: Record<string, CustomModelConfig>;
  orchestrator?: MobOrchestratorInput | null;
  profiles: Record<string, MobProfileBindingInput>;
  runtime?: WireMobRuntimeConfig;
  skills?: Record<string, MobSkillSourceInput>;
  spawn_policy?: MobSpawnPolicyInput | null;
  supervisor?: MobSupervisorSpecInput | null;
  topology?: MobTopologySpecInput | null;
  wiring?: MobWiringRulesInput;
}

export interface MobBackendConfigInput {
  default?: WireMobBackendKind;
  external?: MobExternalBackendConfigInput | null;
}

export interface MobEventRouterConfigInput {
  buffer_size?: number;
  exclude_patterns?: string[] | null;
  include_patterns?: string[] | null;
}

export interface MobExternalBackendConfigInput {
  address_base: string;
  supervisor_bridge?: unknown | null;
}

export interface MobFlowSpecInput {
  description?: string | null;
  root?: MobFrameSpecInput | null;
  steps?: Record<string, MobFlowStepInput>;
}

export interface MobFlowStepInput {
  allowed_tools?: string[] | null;
  blocked_tools?: string[] | null;
  branch?: string | null;
  collection_policy?: MobCollectionPolicyInput;
  condition?: MobConditionExprInput | null;
  depends_on?: string[];
  depends_on_mode?: MobDependencyModeInput;
  dispatch_mode?: MobDispatchModeInput;
  expected_schema_ref?: string | null;
  failure_policy?: MobFlowNodeFailurePolicyInput;
  message: WireContentInput;
  output_format?: MobStepOutputFormatInput | null;
  role: string;
  timeout_ms?: number | null;
}

export interface MobFrameSpecInput {
  nodes: Record<string, MobFlowNodeInput>;
}

export interface MobLimitsSpecInput {
  cancel_grace_timeout_ms?: number | null;
  max_active_frames?: number | null;
  max_active_nodes?: number | null;
  max_flow_duration_ms?: number | null;
  max_frame_depth?: number | null;
  max_orphaned_turns?: number | null;
  max_step_retries?: number | null;
}

export interface MobOrchestratorInput {
  profile: string;
}

export interface MobProfileInput {
  auto_compact_threshold?: number | null;
  backend?: WireMobBackendKind | null;
  durable?: boolean;
  external_addressable?: boolean;
  image_generation_provider?: Provider | null;
  max_inline_peer_notifications?: number | null;
  model: string;
  model_fallback?: ModelFallbackConfig | null;
  output_schema?: OutputSchema | null;
  peer_description?: string;
  provider?: Provider | null;
  provider_params?: WireProviderParamsOverride | null;
  resume_overrides?: WireMobResumeOverrideField[];
  runtime_mode?: WireMobRuntimeMode;
  self_hosted_server_id?: string | null;
  skills?: string[];
  tools?: MobToolConfigInput;
}

export interface MobRoleWiringRuleInput {
  a: string;
  b: string;
}

export interface MobSupervisorSpecInput {
  escalation_threshold: number;
  escalation_turn_timeout_ms?: number | null;
  role: string;
}

export interface MobToolConfigInput {
  builtins?: boolean;
  bundles?: string[];
  comms?: boolean;
  deny?: string[];
  grant_gated?: WireGrantGatedTools;
  image_generation?: boolean;
  mcp?: string[];
  memory?: boolean;
  mob?: boolean;
  placed_work_orders?: boolean;
  read_only?: boolean;
  schedule?: boolean;
  shell?: boolean;
  web_search?: boolean | null;
  workgraph?: boolean;
}

export interface MobTopologyRuleInput {
  allowed: boolean;
  from_role: string;
  to_role: string;
}

export interface MobTopologySpecInput {
  mode: MobPolicyModeInput;
  rules: MobTopologyRuleInput[];
}

export interface MobWiringRulesInput {
  auto_wire_orchestrator?: boolean;
  role_wiring?: MobRoleWiringRuleInput[];
}

export interface CustomModelConfig {
  call_timeout_secs?: number | null;
  context_window?: number | null;
  display_name?: string | null;
  max_input_tokens?: number | null;
  max_output_tokens?: number | null;
  provider: Provider;
  vision?: boolean | null;
  web_search?: boolean | null;
}

export interface MobMemberSpecWire {
  additional_instructions?: string[] | null;
  agent_identity: string;
  auto_wire_parent?: boolean | null;
  backend?: WireMobBackendKind | null;
  binding?: WireRuntimeBinding | null;
  context?: unknown;
  initial_message?: WireContentInput | null;
  labels?: Record<string, string> | null;
  placement?: WireHostRef | null;
  profile: string;
  runtime_mode?: WireMobRuntimeMode | null;
}

export interface MobReconcileOptionsWire {
  retire_stale?: boolean;
}

export interface MobReconcileReportWire {
  desired?: string[];
  failures?: MobReconcileFailureWire[];
  retained?: string[];
  retired?: string[];
  spawned?: MobSpawnReceiptWire[];
}

export interface MobReconcileFailureWire {
  agent_identity: string;
  error: WireMobError;
  stage: WireMobReconcileStage;
}

export interface WireHostBindingDescriptor {
  address: string;
  bootstrap_token: BridgeBootstrapToken;
  identity: WireTrustedPeerIdentity;
  kind: WireHostBindingDescriptorKind;
  live_endpoint?: string | null;
}

export interface WireGrantRecord {
  expires_at_ms?: number | null;
  principal: string;
  scopes: WireControlScope[];
}

export interface WireMemberLifecycleCapabilities {
  resume_after_restart: boolean;
  revisions: boolean;
  transcript_edits: boolean;
}

export interface ToolCategoryOverrides {
  builtins?: ToolCategoryOverride;
  comms?: ToolCategoryOverride;
  image_generation?: ToolCategoryOverride;
  memory?: ToolCategoryOverride;
  mob?: ToolCategoryOverride;
  schedule?: ToolCategoryOverride;
  shell?: ToolCategoryOverride;
  web_search?: ToolCategoryOverride;
  workgraph?: ToolCategoryOverride;
}

export interface WireDesiredLocalCallbackTool {
  description: string;
  input_schema: unknown;
  name: string;
}

export interface WireMemberToolDeclaration {
  application_policy: ApplicationToolPolicyBinding;
  callback_tools: WireCallbackToolSetDeclaration;
  category_overrides: ToolCategoryOverrides;
  execution: WireMemberToolAccessDeclaration;
}

export interface WireDesiredSessionTarget {
  authority_policy: WireDesiredSessionAuthorityPolicy;
  lineage_generation: number;
  lineage_id: string;
  session_id: string;
}

export interface WireIdentityProfileMemberDeclaration {
  additional_instructions?: string[] | null;
  auth_binding?: WireAuthBindingRef | null;
  budget_limits?: BudgetLimits | null;
  context?: WireOpaqueJson | null;
  execution: WireDesiredExecution;
  external_addressable_override?: boolean | null;
  labels?: Record<string, string> | null;
  model_override?: string | null;
  profile_name: string;
  profile_override?: PortableProfile | null;
  required_env_keys?: string[];
  required_local_callback_tools?: WireDesiredLocalCallbackTool[];
  runtime_mode?: WireMobRuntimeMode | null;
  system_prompt_override?: PortableSystemPrompt | null;
  tool_access_policy?: WireResolvedToolAccessPolicy | null;
}

export interface WireDesiredIdentityEdge {
  a: string;
  b: string;
}

export interface WireIdentityConvergenceStatus {
  active_intent_revision?: number | null;
  agent_identity: string;
  condition: WireIdentityConvergenceCondition;
  decision?: WireIdentityReconcileDecision | null;
  desired_intent_revision?: number | null;
  detail?: string | null;
  observed_at_ms: number;
}

export interface BudgetLimits {
  max_duration?: Duration | null;
  max_tokens?: number | null;
  max_tool_calls?: number | null;
  max_turn_duration?: Duration | null;
}

export interface Duration {
  nanos: number;
  secs: number;
}

export interface OutputSchema {
  compat?: SchemaCompat;
  format?: SchemaFormat;
  name?: string | null;
  schema: MeerkatSchema;
  strict?: boolean;
}

export interface PortableProfile {
  auto_compact_threshold?: number | null;
  durable?: boolean;
  external_addressable?: boolean;
  image_generation_provider?: Provider | null;
  max_inline_peer_notifications?: number | null;
  model: string;
  model_fallback?: ModelFallbackConfig | null;
  output_schema?: WireOpaqueJson | null;
  peer_description?: string;
  provider: Provider;
  provider_params?: WireProviderParamsOverride | null;
  resume_overrides?: WireMobResumeOverrideField[];
  runtime_mode?: WireMobRuntimeMode;
  self_hosted_server_id?: string | null;
  skills?: string[];
  tools?: PortableToolConfig;
}

export interface PortableToolConfig {
  builtins?: boolean;
  comms?: boolean;
  deny?: string[];
  image_generation?: boolean;
  mcp_servers?: Record<string, PortableMcpDecl>;
  memory?: boolean;
  mob?: boolean;
  non_portable_disabled?: WireNonPortableResourceKind[];
  read_only?: boolean;
  schedule?: boolean;
  shell?: boolean;
  web_search?: boolean | null;
  workgraph?: boolean;
}

export interface StructuredProviderExtension {
  body?: string;
  key: string;
  namespace: string;
}

export interface WireGeminiThinkingConfig {
  include_thoughts?: boolean | null;
  thinking_budget?: number | null;
  thinking_level?: WireGeminiThinkingLevel | null;
}

export interface WireOpenAiPromptCacheOptions {
  mode?: WireOpenAiPromptCacheMode | null;
  ttl?: WireOpenAiPromptCacheTtl | null;
}

export interface WireProviderParamsOverride {
  max_output_tokens?: number | null;
  provider_tag?: WireProviderTag | null;
  reasoning?: WireReasoningMode | null;
  reasoning_effort?: unknown | null;
  temperature?: number | null;
  thinking_budget_tokens?: number | null;
  top_p?: number | null;
}

export interface MobStreamCursor {
  epoch: string;
  seq: number;
}

export interface WireMemberInboxQueuedRow {
  from: WireMemberInboxSender;
  interaction_id?: string | null;
  kind: WireMemberInboxItemKind;
  queued_at?: string | null;
}

export interface WireMemberInboxInputRow {
  admission_sequence?: number | null;
  admitted_at: string;
  from: WireMemberInboxSender;
  input_id: string;
  outcome?: Record<string, unknown> | null;
  phase: string;
  updated_at: string;
}

export interface WireMemberInboxDeliveredRow {
  delivered_at?: string | null;
  from: WireMemberInboxSender;
  input_id?: string | null;
  interaction_id?: string | null;
  kind: WireMemberInboxItemKind;
  outcome: WireMemberInboxDeliveredOutcome;
  queued_at?: string | null;
}

export interface WireMemberInboxSenderCounts {
  delivered_kept: WireMemberInboxCountPart;
  from: WireMemberInboxSender;
  queued: WireMemberInboxCountPart;
  running: WireMemberInboxCountPart;
  waiting: WireMemberInboxCountPart;
}

export interface AttentionBindingRequest {
  binding_id: string;
  namespace?: string | null;
  realm_id?: string | null;
}

export interface AttentionBindingResult {
  attention: WorkAttentionBinding;
}

export interface AttentionListRequest {
  namespace?: string | null;
  realm_id?: string | null;
  status?: WorkAttentionStatus | null;
  target?: WorkAttentionTarget | null;
}

export interface AttentionListResult {
  attention: WorkAttentionBinding[];
}

export interface AttentionProjectionPolicy {
  include_parent_context?: boolean;
  max_text_chars?: number;
}

export interface GoalStatusRequest {
  binding_id: string;
  namespace?: string | null;
  realm_id?: string | null;
}

export interface GoalStatusResult {
  attention: WorkAttentionBinding;
  attention_continuity?: AttentionContinuityView | null;
  attention_start_pass?: AttentionStartPass | null;
  attention_turn_starts?: AttentionTurnStarts | null;
  attention_weighing?: AttentionWeighingView | null;
  item: WorkItem;
}

export interface ReadyWorkFilter {
  cursor?: string | null;
  labels?: string[];
  limit?: number | null;
  namespace?: string | null;
  realm_id?: string | null;
}

export interface WorkAttentionBinding {
  binding_id: string;
  created_at: string;
  delegated_authority: AttentionDelegatedAuthority;
  machine_state?: Record<string, unknown>;
  mode: WorkAttentionMode;
  projection_policy?: AttentionProjectionPolicy;
  status: WorkAttentionStatus;
  target: WorkAttentionTarget;
  updated_at: string;
  work_ref: WorkItemRef;
}

export interface WorkGraphEventFilter {
  after_seq?: number | null;
  all_namespaces?: boolean;
  limit?: number | null;
  namespace?: string | null;
  realm_id?: string | null;
}

export interface WorkGraphEventsResponse {
  event_high_water_mark?: number | null;
  events: WorkGraphEvent[];
  next_after_seq?: number | null;
  truncated?: boolean | null;
}

export interface WorkGraphFeedPage {
  event_high_water_mark?: number | null;
  events: WorkGraphEventRecord[];
  next_after_seq?: number | null;
  truncated?: boolean | null;
}

export interface WorkGraphIdParams {
  id: string;
  namespace?: string | null;
  realm_id?: string | null;
}

export interface WorkGraphItemsResponse {
  anchor_event_seq?: number | null;
  changed_since_anchor?: boolean | null;
  items: WorkItem[];
  next_cursor?: string | null;
  total_items?: number | null;
  truncated?: boolean | null;
}

export interface WorkGraphSnapshot {
  all_namespaces: boolean;
  anchor_event_seq?: number | null;
  attention?: WorkAttentionBinding[];
  captured_at: string;
  changed_since_anchor?: boolean | null;
  edges: WorkEdge[];
  event_high_water_mark?: number | null;
  items: WorkItem[];
  namespace?: string | null;
  next_cursor?: string | null;
  ready_item_ids: string[];
  realm_id: string;
  total_items?: number | null;
  truncated?: boolean | null;
}

export interface WorkGraphSnapshotFilter {
  all_namespaces?: boolean;
  cursor?: string | null;
  include_terminal?: boolean;
  labels?: string[];
  limit?: number | null;
  namespace?: string | null;
  realm_id?: string | null;
  statuses?: WorkStatus[];
}

export interface WorkItem {
  cancelled_child_join_policy: "require_success" | "propagate" | "accept";
  claim?: WorkItemClaim | null;
  completion_policy: WorkCompletionPolicy;
  created_at: string;
  description?: string | null;
  due_at?: string | null;
  evidence_refs?: WorkEvidenceRef[];
  external_refs?: WorkItemExternalRef[];
  failed_child_join_policy: "require_success" | "propagate" | "accept";
  id: string;
  labels?: string[];
  machine_state: Record<string, unknown>;
  namespace: string;
  not_before?: string | null;
  owner?: WorkItemOwner | null;
  priority: "low" | "medium" | "high";
  realm_id: string;
  revision: number;
  snoozed_until?: string | null;
  status: "open" | "in_progress" | "blocked" | "completed" | "cancelled" | "failed";
  terminal_at?: string | null;
  title: string;
  updated_at: string;
}

export interface WorkItemFilter {
  all_namespaces?: boolean;
  cursor?: string | null;
  include_terminal?: boolean;
  labels?: string[];
  limit?: number | null;
  namespace?: string | null;
  realm_id?: string | null;
  statuses?: WorkStatus[];
}

export interface WorkItemRef {
  item_id: string;
  namespace: string;
  realm_id: string;
}

export interface WorkItemView {
  cancelled_child_join_policy: "require_success" | "propagate" | "accept";
  claim?: WorkItemClaim | null;
  completion_policy: WorkCompletionPolicy;
  created_at: string;
  description?: string | null;
  due_at?: string | null;
  evidence_refs?: WorkEvidenceRef[];
  external_refs?: WorkItemExternalRef[];
  failed_child_join_policy: "require_success" | "propagate" | "accept";
  finish_by?: string | null;
  id: string;
  labels?: string[];
  machine_state: Record<string, unknown>;
  namespace: string;
  not_before?: string | null;
  owner?: WorkItemOwner | null;
  priority: "low" | "medium" | "high";
  realm_id: string;
  revision: number;
  snoozed_until?: string | null;
  status: "open" | "in_progress" | "blocked" | "completed" | "cancelled" | "failed";
  terminal_at?: string | null;
  title: string;
  updated_at: string;
  wait_note?: WorkWaitNote | null;
}

export interface WorkWaitNote {
  reason: string;
  resume_when: string;
}

export interface WorkOrderErrorData {
  work_order_refusal: WireWorkOrderRefusal;
}

export interface WorkOrderFilter {
  acceptor?: WorkOrderDesignation | null;
  counterpart_order?: string | null;
  cursor?: string | null;
  exchange?: WorkExchangeId | null;
  item_id?: string | null;
  limit?: number | null;
  mine?: WorkOrderRole | null;
  namespace?: string | null;
  offerer?: WorkOrderDesignation | null;
  parent_item_id?: string | null;
  realm_id?: string | null;
  states?: WorkOrderState[];
}

export interface WorkOrderIdParams {
  order_id: string;
}

export interface WorkOrderRead {
  acceptor: WorkOrderParty;
  carried?: WorkOrderCarried | null;
  closure?: Record<string, unknown> | null;
  counterpart_order?: string | null;
  created_at: string;
  decisions?: Record<string, unknown>[];
  files_unavailable?: boolean;
  id: string;
  kind: WorkOrderKind;
  namespace: string;
  offerer: WorkOrderParty;
  parent?: Record<string, unknown> | null;
  protocol: number;
  realm_id: string;
  standing: WorkOrderStanding;
  state: WorkOrderState;
  subject: { item: Record<string, unknown> } | { proposed: ProposedWorkItem };
  superseded_by?: string | null;
  supersedes?: string | null;
  terminal_at?: string | null;
  terms?: Record<string, unknown>;
  updated_at: string;
  version: number;
}

export interface WorkOrdersResult {
  next_cursor?: string | null;
  orders: WorkOrderRead[];
}

export interface WorkRegisterCitation {
  approval: WorkRuling;
  body_bytes: number;
  content_sha256: string;
  key: string;
  namespace: string;
  original_speaker: string;
  proposed_by: WorkActorRecord;
  revision: string;
  session_id: string;
  words: string;
}

export interface WorkRegisterCiteParams {
  key: string;
  namespace: string;
  proposal_id: WorkProposalId;
  responsibility_id: WorkResponsibilityId;
  ruling_id: WorkRulingId;
  topic: WorkDecisionTopic;
  work_id: string;
}

export interface WorkRegisterErrorData {
  work_register_refusal: WireWorkRegisterRefusal;
}

export interface WorkRegisterInputParams {
  input: WorkRegisterInput;
  input_key: WorkAdmissionKey;
}

export interface WorkRegisterReadParams {
  responsibility_id?: WorkResponsibilityId | null;
  work_id?: string | null;
}

export interface WorkRegisterReadback {
  delegated?: WorkDelegationRead[];
  deleted?: WorkRulingRead[];
  lapsed?: WorkRulingRead[];
  operative?: WorkRulingRead[];
  proposals?: WorkProposal[];
  reader_role: WorkRegisterRole;
  responsibility: WorkResponsibility;
  revoked?: WorkRulingRead[];
  spent?: WorkRulingRead[];
  superseded?: WorkRulingRead[];
}

export interface WorkWaitStatusPage {
  truncated?: boolean;
  waits: WorkWaitStatusRow[];
}

export interface WorkWaitStatusRequest {
  item_id?: string | null;
  limit?: number | null;
  namespace?: string | null;
  owed_only?: boolean;
  realm_id?: string | null;
  wait_id?: string | null;
  waiter?: GoalAttentionTarget | null;
}

export interface WorkWaitStatusRow {
  created_at: string;
  deadline_at: string;
  ended_at?: string | null;
  ended_by?: WorkWaitEndedBy | null;
  evidence_count_at_open?: number | null;
  item_id: string;
  on?: WorkWaitOn;
  owner_wake: WorkWaitWakeState;
  state: WorkWaitState;
  until: WorkWaitCondition;
  wait_id: string;
  waiter_wake: WorkWaitWakeState;
}

export interface AttentionReconciliationView {
  acknowledged_incomplete_end_starts: number;
  at: string;
  item_revision: number;
  kept_marked_item_revision: number;
  principal: string;
  reason: string;
  reconciled_from: AttentionWeighingRecordValue;
  starts: number;
}

export interface ProposedWorkItem {
  description?: string | null;
  title: string;
}

export interface WorkActorRecord {
  party: WorkOrderParty;
  source: WorkActorSource;
}

export interface WorkAdmission {
  key: WorkAdmissionKey;
  request_digest: string;
}

export interface WorkDeciderBinding {
  at: string;
  bound_by: WorkActorRecord;
  grant: WorkDecisionGrant;
  party: WorkOrderParty;
  scope: WorkDecisionScope;
}

export interface WorkDecisionIdentity {
  principal: PrincipalRef;
}

export interface WorkDecisionTerms {
  authority: WorkDecisionAuthority;
  duration: WorkDecisionDuration;
  expires_at?: string | null;
  review_at?: string | null;
  subject: WorkDecisionSubject;
}

export interface WorkDecisionGrant {
  reference: WorkGrantRef;
  source: WorkGrantSource;
}

export interface WorkDecisionInterpretation {
  certainty: WorkDecisionCertainty;
  context: string;
  duration: WorkDecisionDuration;
  quote: string;
  strength: WorkDecisionStrength;
}

export interface WorkDelegationRead {
  responsibility: WorkResponsibilityId;
  responsible: WorkOrderParty;
  work: string;
}

export interface WorkEdge {
  created_at: string;
  from_id: string;
  kind: WorkEdgeKind;
  namespace: string;
  realm_id: string;
  to_id: string;
}

export interface WorkEvidenceRef {
  confirmation_kind?: WorkEvidenceKind | null;
  confirming_owner_key?: WorkOwnerKey | null;
  execution_binding_id?: string | null;
  id: string;
  kind: string;
  label?: string | null;
  summary?: string | null;
  withdraws?: string[];
}

export interface WorkGraphEvent {
  at: string;
  facts?: unknown[];
  item_id?: string | null;
  kind: WorkGraphEventKind;
  namespace: string;
  payload?: unknown;
  realm_id: string;
  seq?: number | null;
}

export interface WorkGraphEventRecord {
  actor?: WorkOwnerKey | null;
  at: string;
  facts?: unknown[];
  item_id?: string | null;
  kind: WorkGraphEventKind;
  namespace: string;
  payload?: unknown;
  previous_labels?: string[] | null;
  realm_id: string;
  seq?: number | null;
}

export interface WorkMemberSeat {
  member_generation: number;
  mob_incarnation: string;
}

export interface WorkOwnerKey {
  id: string;
  kind: WorkOwnerKind;
}

export interface WorkParticipant {
  at: string;
  named_by: WorkActorRecord;
  party: WorkOrderParty;
  role: WorkParticipantRole;
}

export interface WorkProposal {
  affects: string[];
  answers?: WorkProposalAnswer[];
  created_at: string;
  id: WorkProposalId;
  proposer: WorkActorRecord;
  proposer_role: WorkRegisterRole;
  question: string;
  responsibility: WorkResponsibilityId;
  ruling?: WorkRulingId | null;
  scope: WorkDecisionScope;
  state: WorkProposalState;
}

export interface WorkProposalAnswer {
  at: string;
  by: WorkActorRecord;
  interpretation?: WorkDecisionInterpretation | null;
  role: WorkRegisterRole;
  text: string;
}

export interface WorkRegisterReceipt {
  at: string;
  child_id?: WorkResponsibilityId | null;
  identity: WorkAdmission;
  proposal_id?: WorkProposalId | null;
  responsibility_id: WorkResponsibilityId;
  responsibility_version: number;
  ruling_id?: WorkRulingId | null;
  step: WorkRegisterStep;
  supersedes?: WorkRulingId | null;
}

export interface WorkResponsibility {
  created_at: string;
  decider?: WorkDeciderBinding | null;
  delegated_by?: WorkActorRecord | null;
  id: WorkResponsibilityId;
  namespace: string;
  parent?: WorkResponsibilityId | null;
  participants?: WorkParticipant[];
  predecessors?: WorkResponsibilityTenure[];
  realm_id: string;
  responsible: WorkOrderParty;
  state: WorkResponsibilityState;
  updated_at: string;
  version: number;
  work: string;
}

export interface WorkResponsibilityTenure {
  party: WorkOrderParty;
  succession_generation?: number | null;
  until: string;
}

export interface WorkRuling {
  affects: string[];
  decider: WorkActorRecord;
  deletion?: WorkRulingRevocation | null;
  exceptions?: WorkRulingException[];
  grant: WorkDecisionGrant;
  id: WorkRulingId;
  proposal: WorkProposalId;
  reason?: string | null;
  responsibility: WorkResponsibilityId;
  revocation?: WorkRulingRevocation | null;
  ruled_at: string;
  scope: WorkDecisionScope;
  spend?: WorkRulingSpend | null;
  state: WorkRulingState;
  statement: string;
  superseded_by?: WorkRulingId | null;
  supersedes?: WorkRulingId | null;
  verdict: WorkVerdict;
}

export interface WorkRulingException {
  text: string;
  work?: string | null;
}

export interface WorkRulingRead {
  inherited_from?: WorkResponsibilityId | null;
  ruling: WorkRuling;
}

export interface WorkRulingRevocation {
  actor: WorkActorRecord;
  at: string;
  grant: WorkDecisionGrant;
  reason: string;
  responsibility_version: number;
}

export interface WorkRulingSpend {
  action_id: string;
  actor: WorkActorRecord;
  at: string;
  grant: WorkDecisionGrant;
  responsibility_version: number;
}

export interface WorkItemClaim {
  claim_revision?: number | null;
  claimed_at: string;
  expiry_observed_at?: string | null;
  lease_expires_at?: string | null;
  owner: WorkItemOwner;
}

export interface WorkItemExternalRef {
  id: string;
  kind: string;
  url?: string | null;
}

export interface WorkItemOwner {
  display_name?: string | null;
  key: WorkOwnerKey;
}

export interface BridgeAck {
  ok: boolean;
}

export interface BridgeBindPayload {
  bootstrap_token: BridgeBootstrapToken;
  epoch: number;
  expected_address: string;
  expected_peer_id: string;
  member: Record<string, unknown>;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeBindResponse {
  address: string;
  capabilities: BridgeCapabilities;
  member_fence: Record<string, unknown>;
  peer_id: string;
}

export interface BridgeCapabilities {
  approval_forwarding?: boolean;
  autonomous_members?: boolean;
  current_protocol_version?: BridgeProtocolVersion;
  default_protocol_version?: BridgeProtocolVersion;
  deliver_member_input?: boolean;
  destroy_member?: boolean;
  durable_sessions?: boolean;
  engine_version?: string;
  forked_participants?: boolean;
  hard_cancel_member?: boolean;
  interrupt_member?: boolean;
  mcp?: boolean;
  member_work_orders?: boolean;
  memory_store?: boolean;
  observe_member?: boolean;
  resolvable_providers?: Provider[];
  retire_member?: boolean;
  rotation_observe_hold?: boolean;
  run_start_hold?: boolean;
  supported_protocol_versions?: BridgeProtocolVersion[];
  tracked_input_cancel?: boolean;
  unwire_member?: boolean;
  wire_member?: boolean;
}

export interface BridgeDeliveryPayload {
  bounded_result_spec?: Record<string, unknown> | null;
  content: ContentInput;
  epoch: number;
  expected_member?: BridgeMemberIncarnation | null;
  handling_mode: HandlingMode;
  injected_context?: ContentInput[];
  input_id: string;
  objective_id?: string | null;
  outcome_tracking?: "interaction" | null;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
  system_prompt?: string | null;
  transcript_interaction_id?: string | null;
  transient_turn_context?: string | null;
  turn?: BridgeTurnDirective | null;
}

export interface BridgeDeliveryResponse {
  canonical_input_id?: string | null;
  input_id: string;
  outcome: BridgeDeliveryOutcome;
}

export interface BridgeDestroyResponse {
  inputs_abandoned: number;
}

export interface BridgeHardCancelPayload {
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  expected_run_id: RunId;
  operation_id: OperationId;
  protocol_version: BridgeProtocolVersion;
  reason: string;
  supervisor: BridgePeerSpec;
}

export interface BridgeObservationResponse {
  accepting_inputs?: boolean | null;
  current_run_id?: string | null;
  last_error?: string | null;
  observed_at: string;
  peer_connectivity?: BridgePeerConnectivity | null;
  state: BridgeMemberRuntimeState;
}

export interface BridgePeerSpec {
  address: string;
  name: string;
  peer_id: string;
  pubkey?: number[];
}

export interface BridgePeerWiringPayload {
  epoch: number;
  mob_peer_overlay?: BridgeMobPeerOverlayHandoff | null;
  peer_spec: BridgePeerSpec;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeRetireResponse {
  outcome: Record<string, unknown>;
}

export interface BridgeSupervisorPayload {
  epoch: number;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface CommsChecksumTokenParams {
  subject: string;
}

export interface CommsChecksumTokenResult {
  request_intent: CommsChecksumTokenResultIntent;
  request_subject: string;
  token: string;
}

export interface CommsPeerLifecycleParams {
  description?: string | null;
  peer: string;
  peer_spec?: BridgePeerSpec | null;
  role?: string | null;
}

export interface CommsPeersParams {
  session_id: string;
}

export interface PeerAddress {
  endpoint: string;
  transport: PeerTransport;
}

export interface PeerCapabilitySet {
  extensions?: Record<string, unknown>;
  version?: number;
}

export interface PeerDirectoryEntry {
  address: PeerAddress;
  capabilities: PeerCapabilitySet;
  meta: Record<string, unknown>;
  name: PeerName;
  peer_id: PeerId;
  sendable_kinds: PeerSendability[];
  source: PeerDirectorySource;
}

export interface CommsPeersResult {
  peers: PeerDirectoryEntry[];
}

export interface SessionStreamOpenParams {
  session_id: string;
}

export interface SessionStreamOpenResult {
  opened: boolean;
  session_id: string;
  stream_id: string;
}

export interface SessionStreamCloseParams {
  stream_id: string;
}

export interface SessionStreamCloseResult {
  already_closed: boolean;
  closed: boolean;
  stream_id: string;
}

export interface BridgeHostCapabilityRequirements {
  autonomous_members: boolean;
  durable_sessions: boolean;
  protocol_v4: boolean;
  tracked_input_cancel: boolean;
}

export interface BridgeMemberIncarnation {
  agent_identity: string;
  binding_generation: number;
  fence_token: number;
  generation: number;
  host_id: string;
  member_session_id: string;
  mob_id: string;
}

export interface BridgeTurnCorrelation {
  run_id: string;
  step_id: string;
}

export interface BridgeTurnDirective {
  correlation: BridgeTurnCorrelation;
  tool_overlay?: PublicTurnToolOverlay | null;
}

export interface BridgeTurnOutcomeAck {
  fence_token: number;
  generation: number;
  input_id: string;
}

export interface WireFlowFailureDetail {
  original_utf8_bytes: number;
  text: string;
  truncated: boolean;
}

export interface BridgeTurnOutcomeRecord {
  bounded_result?: unknown | null;
  fence_token: number;
  generation: number;
  input_id: string;
  outcome: WireFlowTurnOutcome;
  terminal_seq: number;
}

export interface BridgeMobPeerOverlayHandoff {
  peer_specs: BridgePeerSpec[];
  recipient_peer_id: string;
  topology_epoch: number;
}

export type RunId = string;

export type OperationId = string;

export interface BridgeEventCursorTail {
  cursor: "tail";
}

export interface BridgeEventCursorAt {
  cursor: "at";
  generation: number;
  seq: number;
}

export type BridgeEventCursor = BridgeEventCursorTail | BridgeEventCursorAt;

export type BridgeOutboundTaintTarget = "peer_only" | { placed: BridgeMemberIncarnation };

export interface BridgeTrackedInputCancelOutcomeNoEffect {
  outcome: "no_effect";
}

export interface BridgeTrackedInputCancelOutcomeCancelled {
  outcome: "cancelled";
}

export interface BridgeTrackedInputCancelOutcomeTerminal {
  outcome: "terminal";
  record: BridgeTurnOutcomeRecord;
}

export type BridgeTrackedInputCancelOutcome = BridgeTrackedInputCancelOutcomeNoEffect | BridgeTrackedInputCancelOutcomeCancelled | BridgeTrackedInputCancelOutcomeTerminal;

export type LiveOpenTransport = "websocket" | "webrtc";

export interface WireFlowTurnOutcomeExtractionFailedPayload {
  detail: WireFlowFailureDetail;
}

export interface WireFlowTurnOutcomeExtractionFailed {
  extraction_failed: WireFlowTurnOutcomeExtractionFailedPayload;
}

export interface WireFlowTurnOutcomeRunFailedPayload {
  detail: WireFlowFailureDetail;
}

export interface WireFlowTurnOutcomeRunFailed {
  run_failed: WireFlowTurnOutcomeRunFailedPayload;
}

export interface WireFlowTurnOutcomeInteractionFailedPayload {
  detail: WireFlowFailureDetail;
}

export interface WireFlowTurnOutcomeInteractionFailed {
  interaction_failed: WireFlowTurnOutcomeInteractionFailedPayload;
}

export type WireFlowTurnOutcome = "run_completed" | "extraction_succeeded" | "interaction_complete" | "interaction_callback_pending" | "channel_closed" | WireFlowTurnOutcomeExtractionFailed | WireFlowTurnOutcomeRunFailed | WireFlowTurnOutcomeInteractionFailed;

export type AuthErrorKind = "missing_secret" | "unsupported_combination" | "missing_required_metadata" | "workspace_mismatch" | "stale_credential" | "refresh_required" | "lease_absent" | "user_reauth_required" | "expired" | "refresh_failed" | "resolve_required" | "interactive_login_required" | "host_owned_unavailable" | "io" | "other" | "credential_access_denied" | "credential_interaction_required" | "credential_access_pending" | "credential_store_unavailable" | "source_unavailable";

export type ConnectionTargetErrorKind = "missing_realm" | "unknown_realm" | "missing_default_binding" | "invalid_realm_id" | "invalid_binding_id" | "realm_config_invalid" | "binding_invalid" | "provider_mismatch" | "realm_chain";

export type WireControlScope = "list" | "read_history" | "subscribe_events" | "send_command" | "cancel" | "retire" | "wire_topology" | "live" | "admin_host" | "admin_grants";

export interface MemberBuildRejectionUnknownProviderForModelPayload {
  model: string;
}

export interface MemberBuildRejectionUnknownProviderForModel {
  unknown_provider_for_model: MemberBuildRejectionUnknownProviderForModelPayload;
}

export interface MemberBuildRejectionBindingUnresolvablePayload {
  kind: ConnectionTargetErrorKind;
}

export interface MemberBuildRejectionBindingUnresolvable {
  binding_unresolvable: MemberBuildRejectionBindingUnresolvablePayload;
}

export interface MemberBuildRejectionProviderAuthPayload {
  binding_id?: BindingId | null;
  kind: AuthErrorKind;
  provider?: Provider | null;
  realm_id?: RealmId | null;
}

export interface MemberBuildRejectionProviderAuth {
  provider_auth: MemberBuildRejectionProviderAuthPayload;
}

export interface MemberBuildRejectionSelfHostedServerMissingPayload {
  server_id: string;
}

export interface MemberBuildRejectionSelfHostedServerMissing {
  self_hosted_server_missing: MemberBuildRejectionSelfHostedServerMissingPayload;
}

export type MemberBuildRejection = MemberBuildRejectionUnknownProviderForModel | MemberBuildRejectionBindingUnresolvable | MemberBuildRejectionProviderAuth | MemberBuildRejectionSelfHostedServerMissing;

export interface ForkInstructionRefusalCausePolicyRefuses {
  kind: "policy_refuses";
}

export interface ForkInstructionRefusalCauseNotEffectiveInSource {
  kind: "not_effective_in_source";
}

export interface ForkInstructionRefusalCauseLineageBodyBudgetExceeded {
  kind: "lineage_body_budget_exceeded";
  max_bytes: number;
}

export interface ForkInstructionRefusalCauseActivation {
  code: "invalid_request" | "digest_mismatch" | "effective_activation_conflict" | "activation_identity_conflict" | "immutable_revision_conflict" | "recorded_but_not_effective" | "inherited_activation_requires_explicit_activation" | "malformed_activation_history";
  kind: "activation";
}

export interface ForkInstructionRefusalCauseMemberHostUnsupported {
  kind: "member_host_unsupported";
}

export interface ForkInstructionRefusalCauseHeadBodyRetired {
  kind: "head_body_retired";
}

export type ForkInstructionRefusalCause = ForkInstructionRefusalCausePolicyRefuses | ForkInstructionRefusalCauseNotEffectiveInSource | ForkInstructionRefusalCauseLineageBodyBudgetExceeded | ForkInstructionRefusalCauseActivation | ForkInstructionRefusalCauseMemberHostUnsupported | ForkInstructionRefusalCauseHeadBodyRetired;

export interface ForkInstructionRefusal {
  cause: ForkInstructionRefusalCause;
  keys: unknown[][];
  skills?: SkillKey[];
  unreadable_skill_loads?: number;
}

export type ToolConfigChangeDomain = "tool_scope" | "deferred_catalog";

export type ToolConfigChangeOperation = "add" | "remove" | "reload";

export type ExternalToolDeltaPhase = "pending" | "applied" | "draining" | "forced" | "failed";

export type ConfinementRefusal = "invalid_requirement" | "invalid_launch" | "unsupported_requirement" | "backend_unavailable" | "preparation_failed" | "untrusted_configuration_source";

export type McpAttachmentRestoreWireOutcome = "suppressed" | "retired" | "rebound" | "account_changed" | "denied" | "unavailable" | "not_current" | "review_required" | "mismatch" | "stage_failed" | "renewal_required";

export interface ToolConfigChangeStatusBoundaryApplied {
  base_changed: boolean;
  kind: "boundary_applied";
  revision: number;
  visible_changed: boolean;
}

export interface ToolConfigChangeStatusDeferredCatalogDelta {
  added_hidden_count: number;
  kind: "deferred_catalog_delta";
  pending_source_count: number;
  removed_hidden_count: number;
}

export interface ToolConfigChangeStatusWarningFailedClosed {
  error: string;
  kind: "warning_failed_closed";
}

export interface ToolConfigChangeStatusExternalToolDelta {
  confinement_refusal?: ConfinementRefusal | null;
  detail?: string | null;
  kind: "external_tool_delta";
  phase: ExternalToolDeltaPhase;
  restore?: McpAttachmentRestoreWireOutcome | null;
}

export type ToolConfigChangeStatus = ToolConfigChangeStatusBoundaryApplied | ToolConfigChangeStatusDeferredCatalogDelta | ToolConfigChangeStatusWarningFailedClosed | ToolConfigChangeStatusExternalToolDelta;

export interface SystemNoticePeer {
  display_name?: string | null;
  id: PeerId;
}

export interface DeferredCatalogDelta {
  added_hidden_names?: ToolName[];
  pending_sources?: string[];
  removed_hidden_names?: ToolName[];
}

export interface ToolConfigChangedPayload {
  applied_at_turn?: number | null;
  deferred_catalog_delta?: DeferredCatalogDelta | null;
  domain?: ToolConfigChangeDomain | null;
  operation: ToolConfigChangeOperation;
  persisted?: boolean;
  settled?: boolean;
  status_info: ToolConfigChangeStatus;
  target: string;
}

export interface ScheduleIdParams {
  schedule_id: string;
}

export interface ListSchedulesParams {
  labels?: Record<string, string> | null;
  limit?: number | null;
  offset?: number | null;
}

export interface ScheduleOccurrencesParams {
  include_terminal?: boolean | null;
  schedule_id: string;
}

export interface UpdateScheduleParams {
  condition?: string | null;
  description?: string | null;
  expected_revision?: number | null;
  expires_at_utc?: string | null;
  labels?: Record<string, string> | null;
  misfire_policy?: Record<string, unknown> | null;
  missing_target_policy?: "skip" | "mark_misfired" | null;
  name?: string | null;
  overdue?: "each" | "latest_only" | null;
  overlap_policy?: "allow_concurrent" | "skip_if_running" | null;
  planning_horizon_days?: number | null;
  planning_horizon_occurrences?: number | null;
  read_at_wake?: Record<string, unknown>[] | null;
  schedule_id: string;
  successor?: string | null;
  target?: Record<string, unknown> | null;
  trigger?: Record<string, unknown> | null;
}

export interface WireContentBlockText {
  text: string;
  type: "text";
}

export interface WireContentBlockImageInline {
  media_type: string;
  type: "image";
  data: string;
  source: "inline";
}

export interface WireContentBlockImageBlob {
  media_type: string;
  type: "image";
  blob_id: string;
  source: "blob";
}

export interface WireContentBlockVideoInline {
  duration_ms: number;
  media_type: string;
  type: "video";
  data: string;
  source: "inline";
}

export interface WireContentBlockVideoUri {
  duration_ms: number;
  media_type: string;
  type: "video";
  source: "uri";
  uri: string;
}

export interface WireContentBlockStructured {
  data: unknown;
  type: "structured";
}

export interface WireContentBlockUnknown {
  type: "unknown";
}

export type WireContentBlock = WireContentBlockText | WireContentBlockImageInline | WireContentBlockImageBlob | WireContentBlockVideoInline | WireContentBlockVideoUri | WireContentBlockStructured | WireContentBlockUnknown;

export type WireContentInput = string | WireContentBlock[];

export type Provider = "anthropic" | "openai" | "gemini" | "self_hosted" | "other";

export type WireMemberRef = string;

export type WireMobBackendKind = "session" | "external";

export type WireMobResumeOverrideField = "model" | "provider" | "provider_params" | "reasoning_effort";

export interface WireRuntimeBindingSession {
  kind: "session";
}

export interface WireRuntimeBindingExternal {
  address: string;
  bootstrap_token?: BridgeBootstrapToken | null;
  identity: WireTrustedPeerIdentity;
  kind: "external";
}

export type WireRuntimeBinding = WireRuntimeBindingSession | WireRuntimeBindingExternal;

export interface WireMemberLaunchModeFresh {
  mode: "fresh";
}

export interface WireMemberLaunchModeResume {
  bridge_session_id: string;
  mode: "resume";
}

export interface WireMemberLaunchModeFork {
  fork_context?: WireForkContext;
  mode: "fork";
  source_member_id: string;
}

export type WireMemberLaunchMode = WireMemberLaunchModeFresh | WireMemberLaunchModeResume | WireMemberLaunchModeFork;

export interface WireForkContextFullHistory {
  type: "full_history";
}

export interface WireForkContextLastMessages {
  count: number;
  type: "last_messages";
}

export type WireForkContext = WireForkContextFullHistory | WireForkContextLastMessages;

export interface WireToolAccessPolicyInherit {
  type: "inherit";
}

export interface WireToolAccessPolicyAllowList {
  type: "allow_list";
  value: string[];
}

export interface WireToolAccessPolicyDenyList {
  type: "deny_list";
  value: string[];
}

export interface WireToolAccessPolicyReadOnly {
  type: "read_only";
}

export type WireToolAccessPolicy = WireToolAccessPolicyInherit | WireToolAccessPolicyAllowList | WireToolAccessPolicyDenyList | WireToolAccessPolicyReadOnly;

export type WireToolFilter = "All" | { Allow: string[] } | { Deny: string[] };

export type WireMemberState = unknown;

export type WireMobMemberStatus = "active" | "retiring" | "broken" | "completed" | "unknown";

export interface WireMemberReloadRefusalRepairBlocked {
  evidence_digest?: string | null;
  kind: "repair_blocked";
  reason: string;
}

export interface WireMemberReloadRefusalUnknown {
  kind: "unknown";
}

export type WireMemberReloadRefusal = WireMemberReloadRefusalRepairBlocked | WireMemberReloadRefusalUnknown;

export type WireMobRuntimeMode = "autonomous_host" | "turn_driven";

export type WireMobKickoffNotices = "wired_peers" | "off";

export type MobSpawnManyFailureCause = "profile_not_found" | "member_not_found" | "member_already_exists" | "not_externally_addressable" | "invalid_transition" | "wiring_error" | "bridge_command_rejected" | "member_restore_failed" | "kickoff_wait_timed_out" | "ready_wait_timed_out" | "definition_error" | "flow_not_found" | "flow_failed" | "run_not_found" | "run_canceled" | "flow_turn_timed_out" | "frame_depth_limit_exceeded" | "frame_atomic_persistence_unavailable" | "spec_revision_conflict" | "schema_validation" | "insufficient_targets" | "topology_violation" | "bridge_delivery_rejected" | "supervisor_escalation" | "unsupported_for_mode" | "missing_member_capability" | "reset_barrier" | "storage_error" | "session_error" | "comms_error" | "callback_pending" | "stale_fence_token" | "stale_event_cursor" | "work_not_found" | "internal";

export type MobSpawnManyResultStatus = "spawned" | "failed";

export type MobSpawnManyResultPayload = MobSpawnManySpawnedResult | MobSpawnManyFailedResult;

export type MobReleaseOutcome = "released" | "nothing_to_release" | "stale";

export type MobKeepNotRecordedReason = "record_failed" | "record_outcome_unknown" | "lifecycle_quiesce_open" | "mob_not_running";

export interface MobCollectionPolicyInputAll {
  type: "all";
}

export interface MobCollectionPolicyInputAny {
  type: "any";
}

export interface MobCollectionPolicyInputQuorum {
  n: number;
  type: "quorum";
}

export type MobCollectionPolicyInput = MobCollectionPolicyInputAll | MobCollectionPolicyInputAny | MobCollectionPolicyInputQuorum;

export interface MobConditionExprInputEq {
  op: "eq";
  path: string;
  value: unknown;
}

export interface MobConditionExprInputIn {
  op: "in";
  path: string;
  values: unknown[];
}

export interface MobConditionExprInputGt {
  op: "gt";
  path: string;
  value: unknown;
}

export interface MobConditionExprInputLt {
  op: "lt";
  path: string;
  value: unknown;
}

export interface MobConditionExprInputAnd {
  exprs: MobConditionExprInput[];
  op: "and";
}

export interface MobConditionExprInputOr {
  exprs: MobConditionExprInput[];
  op: "or";
}

export interface MobConditionExprInputNot {
  expr: MobConditionExprInput;
  op: "not";
}

export type MobConditionExprInput = MobConditionExprInputEq | MobConditionExprInputIn | MobConditionExprInputGt | MobConditionExprInputLt | MobConditionExprInputAnd | MobConditionExprInputOr | MobConditionExprInputNot;

export type MobDependencyModeInput = "all" | "any";

export type MobDispatchModeInput = "fan_out" | "one_to_one" | "fan_in";

export type MobFlowNodeFailurePolicyInput = "escalate" | "continue";

export interface MobFlowNodeInputStep {
  branch?: string | null;
  depends_on?: string[];
  depends_on_mode?: MobDependencyModeInput;
  failure_policy?: MobFlowNodeFailurePolicyInput;
  kind: "step";
  step_id: string;
}

export interface MobFlowNodeInputRepeatUntil {
  body: MobFrameSpecInput;
  depends_on?: string[];
  depends_on_mode?: MobDependencyModeInput;
  failure_policy?: MobFlowNodeFailurePolicyInput;
  kind: "repeat_until";
  loop_id: string;
  max_iterations: number;
  until: MobConditionExprInput;
}

export type MobFlowNodeInput = MobFlowNodeInputStep | MobFlowNodeInputRepeatUntil;

export type MobPolicyModeInput = "advisory" | "strict";

export type MobProfileBindingInput = { realm_profile: string } | MobProfileInput;

export interface MobSkillSourceInputInline {
  content: string;
  source: "inline";
}

export interface MobSkillSourceInputPath {
  path: string;
  source: "path";
}

export type MobSkillSourceInput = MobSkillSourceInputInline | MobSkillSourceInputPath;

export interface MobSpawnPolicyInputNone {
  mode: "none";
}

export interface MobSpawnPolicyInputAuto {
  mode: "auto";
  profile_map: Record<string, string>;
}

export type MobSpawnPolicyInput = MobSpawnPolicyInputNone | MobSpawnPolicyInputAuto;

export type MobStepOutputFormatInput = "json" | "text";

export type WireMobReconcileStage = "spawn" | "retire";

export type WireHostRef = string;

export type WireHostBindPhase = "requested" | "bound";

export type WireProjectionProvenance = "host_claimed" | "controlling_host_verified";

export type WireReachability = "reachable" | "stale" | "unreachable" | "unknown";

export type WireNonPortableResourceKind = "rust_bundles" | "per_spawn_external_tools" | "mob_default_external_tools" | "default_llm_client_override" | "host_surface_mcp_allowlist" | "workgraph_tools";

export type WireMemberPreviewUnavailable = "observation_deadline" | "read_failed" | "session_absent" | "not_observed_while_retiring" | "store_refused";

export type WireMemberRegistrationHookCall = "select_destination" | "select_agent_mandate" | "prepare_member_surface" | "verify_member_surface";

export interface WireContinuationStatusPending {
  state: "pending";
}

export interface WireContinuationStatusAdmitted {
  input_id: string;
  session_id: string;
  state: "admitted";
}

export interface WireContinuationStatusStranded {
  state: "stranded";
}

export interface WireContinuationStatusRefused {
  reason: string;
  state: "refused";
}

export type WireContinuationStatus = WireContinuationStatusPending | WireContinuationStatusAdmitted | WireContinuationStatusStranded | WireContinuationStatusRefused;

export type WireMemberCustodyRestore = "startup_binding" | "cleanup_delivery";

export type WireMemberCustodyDeferralCause = "served_elsewhere" | "hosting_unavailable" | "durable_tail_unprovable" | "store_unavailable" | "store_unreadable";

export type WireMobQuarantineClass = "store_unavailable" | "store_unreadable" | "resume_refused";

export type WireMobRestoreRetryOutcome = "restored" | "held" | "settled" | "not_quarantined";

export type WireMobStanding = "busy" | "idle" | "finished" | "closed" | "stopped" | "unknown" | "unloading" | "held" | "quarantined" | "dormant" | "loading" | "changed" | "set_incomplete" | "absent" | string;

export type WireMobStandingReason = "completed" | "destroyed" | "idle_close" | "last_owner_released" | "stand_down" | "shutdown" | "durability_fail_stop" | "actor_lost" | "dispatch_failed" | string;

export type WireMobUnknownCause = "no_runtime_adapter" | "members_placed" | "sessions_not_readable" | "member_inbox_unread" | "peer_delivery_unconfirmed" | "unstable" | "member_work_unvalidated" | "detached_work_lost" | "aborted_task_left_work" | "session_exit_unread" | "live_channel_unread" | "remote_turn_intents_unread" | "previous_attachment_cleanup" | "inputs_owed_to_no_registration" | "scan_not_run" | "owned_mob_members_unread" | "member_operation_missing" | "observation_timed_out" | "observation_failed" | "members_not_visible" | string;

export type WireJobCancelCause = "origin_session_archived" | string;

export type WireMemberInboxCompleteness = "complete" | "may_be_incomplete" | string;

export type WireMemberInboxUnreadCause = "member_not_built" | "no_comms_runtime" | "comms_read_failed" | "no_runtime_adapter" | "runtime_read_failed" | "not_read" | string;

export type WireMemberInboxItemKind = "message" | "request" | "response" | "ack" | "plain_event" | string;

export interface WireMemberInboxSenderMember {
  agent_identity: string;
  kind: "member";
}

export interface WireMemberInboxSenderPeer {
  display_name?: string | null;
  kind: "peer";
  peer_id: string;
}

export interface WireMemberInboxSenderNoPeer {
  kind: "no_peer";
}

export interface WireMemberInboxSenderNotKnown {
  kind: "not_known";
}

export type WireMemberInboxSender = WireMemberInboxSenderMember | WireMemberInboxSenderPeer | WireMemberInboxSenderNoPeer | WireMemberInboxSenderNotKnown;

export interface WireMemberInboxDeliveredOutcomeRuntime {
  answer: string;
  by: "runtime";
}

export interface WireMemberInboxDeliveredOutcomeControl {
  by: "control";
}

export interface WireMemberInboxDeliveredOutcomeNotKnown {
  by: "not_known";
}

export type WireMemberInboxDeliveredOutcome = WireMemberInboxDeliveredOutcomeRuntime | WireMemberInboxDeliveredOutcomeControl | WireMemberInboxDeliveredOutcomeNotKnown;

export interface WireMemberInboxQueuedPartObserved {
  state: "observed";
  value: WireMemberInboxQueuedRow[];
}

export interface WireMemberInboxQueuedPartNotObserved {
  cause: WireMemberInboxUnreadCause;
  state: "not_observed";
}

export interface WireMemberInboxQueuedPartHidden {
  state: "hidden";
}

export type WireMemberInboxQueuedPart = WireMemberInboxQueuedPartObserved | WireMemberInboxQueuedPartNotObserved | WireMemberInboxQueuedPartHidden;

export interface WireMemberInboxInputsPartObserved {
  state: "observed";
  value: WireMemberInboxInputRow[];
}

export interface WireMemberInboxInputsPartNotObserved {
  cause: WireMemberInboxUnreadCause;
  state: "not_observed";
}

export interface WireMemberInboxInputsPartHidden {
  state: "hidden";
}

export type WireMemberInboxInputsPart = WireMemberInboxInputsPartObserved | WireMemberInboxInputsPartNotObserved | WireMemberInboxInputsPartHidden;

export interface WireMemberInboxDeliveredPartObserved {
  state: "observed";
  value: WireMemberInboxDeliveredRow[];
}

export interface WireMemberInboxDeliveredPartNotObserved {
  cause: WireMemberInboxUnreadCause;
  state: "not_observed";
}

export interface WireMemberInboxDeliveredPartHidden {
  state: "hidden";
}

export type WireMemberInboxDeliveredPart = WireMemberInboxDeliveredPartObserved | WireMemberInboxDeliveredPartNotObserved | WireMemberInboxDeliveredPartHidden;

export interface WireMemberInboxCountPartObserved {
  state: "observed";
  value: number;
}

export interface WireMemberInboxCountPartNotObserved {
  cause: WireMemberInboxUnreadCause;
  state: "not_observed";
}

export interface WireMemberInboxCountPartHidden {
  state: "hidden";
}

export type WireMemberInboxCountPart = WireMemberInboxCountPartObserved | WireMemberInboxCountPartNotObserved | WireMemberInboxCountPartHidden;

export type WireMobRunStatus = "pending" | "running" | "completed" | "failed" | "canceled";

export type WireMobRunUsageAttribution = "session_cumulative";

export type WireWorkExecutionLifecyclePhase = "absent" | "launch_requested" | "launch_uncertain" | "launch_quarantined" | "running" | "evidence_projection_requested" | "failure_evidence_projection_requested" | "cancellation_evidence_projection_requested" | "launch_failure_evidence_projection_requested" | "work_closure_requested" | "flow_failed" | "flow_canceled" | "evidence_projected" | "work_closed" | "launch_failed";

export interface WirePeerConnectivityNotApplicable {
  status: "not_applicable";
}

export interface WirePeerConnectivityProbeTimedOut {
  status: "probe_timed_out";
}

export interface WirePeerConnectivityKnown {
  snapshot: WirePeerConnectivitySnapshot;
  status: "known";
}

export type WirePeerConnectivity = WirePeerConnectivityNotApplicable | WirePeerConnectivityProbeTimedOut | WirePeerConnectivityKnown;

export type WireHostBindingDescriptorKind = "host";

export interface BridgeLiveControlVerbCommitInput {
  verb: "commit_input";
}

export interface BridgeLiveControlVerbInterrupt {
  verb: "interrupt";
}

export interface BridgeLiveControlVerbTruncate {
  audio_played_ms: number;
  content_index: number;
  item_id: string;
  verb: "truncate";
}

export interface BridgeLiveControlVerbRefresh {
  verb: "refresh";
}

export type BridgeLiveControlVerb = BridgeLiveControlVerbCommitInput | BridgeLiveControlVerbInterrupt | BridgeLiveControlVerbTruncate | BridgeLiveControlVerbRefresh;

export interface BridgeLiveControlOutcomeCommitInput {
  status: "committed";
  verb: "commit_input";
}

export interface BridgeLiveControlOutcomeInterrupt {
  status: "interrupted";
  verb: "interrupt";
}

export interface BridgeLiveControlOutcomeTruncate {
  status: "truncated";
  verb: "truncate";
}

export interface BridgeLiveControlOutcomeRefresh {
  status: "queued";
  verb: "refresh";
}

export type BridgeLiveControlOutcome = BridgeLiveControlOutcomeCommitInput | BridgeLiveControlOutcomeInterrupt | BridgeLiveControlOutcomeTruncate | BridgeLiveControlOutcomeRefresh;

export interface ApplicationToolPolicyBindingUnmanaged {
  kind: "unmanaged";
}

export interface ApplicationToolPolicyBindingInherit {
  kind: "inherit";
}

export interface ApplicationToolPolicyBindingProvider {
  kind: "provider";
  policy_id: string;
  provider_id: string;
}

export type ApplicationToolPolicyBinding = ApplicationToolPolicyBindingUnmanaged | ApplicationToolPolicyBindingInherit | ApplicationToolPolicyBindingProvider;

export type ToolCategoryOverride = "inherit" | "enable" | "disable";

export interface WireCallbackToolSetDeclarationInherit {
  kind: "inherit";
}

export interface WireCallbackToolSetDeclarationSet {
  kind: "set";
  tools: WireDesiredLocalCallbackTool[];
}

export type WireCallbackToolSetDeclaration = WireCallbackToolSetDeclarationInherit | WireCallbackToolSetDeclarationSet;

export interface WireMemberToolAccessConstraintAllowNames {
  kind: "allow_names";
  names: string[];
}

export interface WireMemberToolAccessConstraintDenyNames {
  kind: "deny_names";
  names: string[];
}

export interface WireMemberToolAccessConstraintReadOnly {
  kind: "read_only";
}

export type WireMemberToolAccessConstraint = WireMemberToolAccessConstraintAllowNames | WireMemberToolAccessConstraintDenyNames | WireMemberToolAccessConstraintReadOnly;

export interface WireMemberToolAccessDeclarationInherit {
  kind: "inherit";
}

export interface WireMemberToolAccessDeclarationUnrestricted {
  kind: "unrestricted";
}

export interface WireMemberToolAccessDeclarationConstraints {
  constraints: WireMemberToolAccessConstraint[];
  kind: "constraints";
}

export type WireMemberToolAccessDeclaration = WireMemberToolAccessDeclarationInherit | WireMemberToolAccessDeclarationUnrestricted | WireMemberToolAccessDeclarationConstraints;

export interface WireIdentityConvergenceModeDrain {
  kind: "drain";
  max_wait_ms: number;
}

export interface WireIdentityConvergenceModeCancelActive {
  kind: "cancel_active";
}

export type WireIdentityConvergenceMode = WireIdentityConvergenceModeDrain | WireIdentityConvergenceModeCancelActive;

export type WireIdentityAdoptionPrecondition = "expected_absent";

export type WireDesiredSessionAuthorityPolicy = "require_existing";

export interface WireDesiredExecutionControllingSession {
  execution: "controlling_session";
}

export interface WireDesiredExecutionAnyBoundHostSession {
  execution: "any_bound_host_session";
}

export interface WireDesiredExecutionPlacedSession {
  execution: "placed_session";
  host_id: string;
}

export interface WireDesiredExecutionExternal {
  address: string;
  execution: "external";
  identity: WireTrustedPeerIdentity;
}

export type WireDesiredExecution = WireDesiredExecutionControllingSession | WireDesiredExecutionAnyBoundHostSession | WireDesiredExecutionPlacedSession | WireDesiredExecutionExternal;

export interface WireIdentityAdoptionOutcomeAdopted {
  desired_revision: number;
  outcome: "adopted";
}

export interface WireIdentityAdoptionOutcomePreconditionConflict {
  actual_revision: number;
  outcome: "precondition_conflict";
}

export interface WireIdentityAdoptionOutcomeRequestConflict {
  outcome: "request_conflict";
  request_id: string;
}

export type WireIdentityAdoptionOutcome = WireIdentityAdoptionOutcomeAdopted | WireIdentityAdoptionOutcomePreconditionConflict | WireIdentityAdoptionOutcomeRequestConflict;

export type WireIdentityConvergenceCondition = "pending" | "reconciling" | "converged" | "backoff" | "repair_blocked" | "quarantined" | "tombstoned" | "suspended" | "drain_blocked";

export type WireIdentityReconcileDecision = "backoff" | "repair_blocked" | "acquire_lease" | "await_lease" | "close_member_admission" | "await_member_drain" | "drain_blocked" | "cancel_active_member" | "seal_retirement_proven" | "seal_session_creation_consumed" | "ensure_session_authority" | "ensure_runtime_registration" | "await_external_binding_ceremony" | "ensure_external_binding_receipt" | "ensure_external_binding" | "ensure_member_materialization" | "ensure_initial_delivery_receipt" | "ensure_initial_delivery" | "await_initial_delivery" | "reconcile_wiring" | "retire_member_materialization" | "retire_runtime_registration" | "release_session_authority" | "converged" | "tombstoned" | "quarantined";

export interface WireMemberToolCommitOutcomeCommitted {
  desired_revision: number;
  outcome: "committed";
}

export interface WireMemberToolCommitOutcomeNoChange {
  desired_revision: number;
  outcome: "no_change";
}

export interface WireMemberToolCommitOutcomeRevisionConflict {
  actual: number;
  expected: number;
  outcome: "revision_conflict";
}

export interface WireMemberToolCommitOutcomeRequestConflict {
  outcome: "request_conflict";
  request_id: string;
}

export interface WireMemberToolCommitOutcomeMemberAbsent {
  outcome: "member_absent";
}

export interface WireMemberToolCommitOutcomeInvalidDeclaration {
  outcome: "invalid_declaration";
  reason: string;
}

export type WireMemberToolCommitOutcome = WireMemberToolCommitOutcomeCommitted | WireMemberToolCommitOutcomeNoChange | WireMemberToolCommitOutcomeRevisionConflict | WireMemberToolCommitOutcomeRequestConflict | WireMemberToolCommitOutcomeMemberAbsent | WireMemberToolCommitOutcomeInvalidDeclaration;

export interface WireIdentityConvergenceResolutionOutcomeResolved {
  active_revision: number;
  desired_revision: number;
  outcome: "resolved";
}

export interface WireIdentityConvergenceResolutionOutcomeDesiredRevisionConflict {
  actual: number;
  expected: number;
  outcome: "desired_revision_conflict";
}

export interface WireIdentityConvergenceResolutionOutcomeActiveRevisionConflict {
  actual: number;
  expected: number;
  outcome: "active_revision_conflict";
}

export interface WireIdentityConvergenceResolutionOutcomeNotBlocked {
  outcome: "not_blocked";
}

export interface WireIdentityConvergenceResolutionOutcomeMemberAbsent {
  outcome: "member_absent";
}

export interface WireIdentityConvergenceResolutionOutcomeRequestConflict {
  outcome: "request_conflict";
  request_id: string;
}

export type WireIdentityConvergenceResolutionOutcome = WireIdentityConvergenceResolutionOutcomeResolved | WireIdentityConvergenceResolutionOutcomeDesiredRevisionConflict | WireIdentityConvergenceResolutionOutcomeActiveRevisionConflict | WireIdentityConvergenceResolutionOutcomeNotBlocked | WireIdentityConvergenceResolutionOutcomeMemberAbsent | WireIdentityConvergenceResolutionOutcomeRequestConflict;

export type BindingId = string;

export type ModelFallbackTrigger = "capacity" | "provider_unavailable" | "transport" | "empty_output";

export type MeerkatSchema = unknown;

export interface PortableMcpDeclStdio {
  access?: { allowed_operations: string[] } | null;
  args?: string[];
  command: string;
  connect_timeout_secs?: number | null;
  required_env_keys?: string[];
  tool_names?: Record<string, string>;
  transport: "stdio";
}

export interface PortableMcpDeclHttp {
  access?: { allowed_operations: string[] } | null;
  connect_timeout_secs?: number | null;
  http_transport?: McpHttpTransport | null;
  oauth_account?: string | null;
  required_header_names?: string[];
  tool_names?: Record<string, string>;
  transport: "http";
  url: string;
}

export type PortableMcpDecl = PortableMcpDeclStdio | PortableMcpDeclHttp;

export interface PortableSystemPromptSet {
  prompt: "set";
  text: string;
}

export interface PortableSystemPromptDisable {
  prompt: "disable";
}

export type PortableSystemPrompt = PortableSystemPromptSet | PortableSystemPromptDisable;

export type ProfileId = string;

export type RealmId = string;

export type SchemaCompat = "lossy" | "strict";

export type SchemaFormat = "meerkat_v1";

export type WireAnthropicCacheControlPolicy = "disabled" | "automatic" | "system_prefix" | "system_and_conversation";

export type WireAnthropicCacheTtl = "5m" | "1h";

export interface WireAnthropicCompactionConfigAuto {
  kind: "auto";
}

export interface WireAnthropicCompactionConfigCustom {
  edit: unknown;
  kind: "custom";
}

export type WireAnthropicCompactionConfig = WireAnthropicCompactionConfigAuto | WireAnthropicCompactionConfigCustom;

export type WireAnthropicContextWindow = "one_megabyte";

export type WireAnthropicEffort = "low" | "medium" | "high" | "max" | "xhigh";

export interface WireAnthropicInferenceGeoUs {
  kind: "us";
}

export interface WireAnthropicInferenceGeoGlobal {
  kind: "global";
}

export interface WireAnthropicInferenceGeoOther {
  kind: "other";
  region: string;
}

export type WireAnthropicInferenceGeo = WireAnthropicInferenceGeoUs | WireAnthropicInferenceGeoGlobal | WireAnthropicInferenceGeoOther;

export interface WireAnthropicThinkingConfigAdaptive {
  type: "adaptive";
}

export interface WireAnthropicThinkingConfigEnabled {
  budget_tokens: number;
  type: "enabled";
}

export interface WireAnthropicThinkingConfigBetweenTools {
  type: "between_tools";
}

export interface WireAnthropicThinkingConfigDisabled {
  type: "disabled";
}

export type WireAnthropicThinkingConfig = WireAnthropicThinkingConfigAdaptive | WireAnthropicThinkingConfigEnabled | WireAnthropicThinkingConfigBetweenTools | WireAnthropicThinkingConfigDisabled;

export type WireGeminiThinkingLevel = "minimal" | "low" | "medium" | "high";

export type WireOpaqueJson = string;

export type WireOpenAiPromptCacheMode = "implicit" | "explicit";

export type WireOpenAiPromptCacheRetention = "in_memory" | "24h";

export type WireOpenAiPromptCacheTtl = "30m" | "12h";

export type WireOpenAiReasoningContext = "auto" | "current_turn" | "all_turns";

export type WireOpenAiReasoningMode = "standard" | "pro";

export type WireOpenAiTextVerbosity = "low" | "medium" | "high";

export interface WireProviderTagAnthropic {
  cache_control?: WireAnthropicCacheControlPolicy | null;
  cache_ttl?: WireAnthropicCacheTtl | null;
  compaction?: WireAnthropicCompactionConfig | null;
  context?: WireAnthropicContextWindow | null;
  effort?: WireAnthropicEffort | null;
  inference_geo?: WireAnthropicInferenceGeo | null;
  provider: "anthropic";
  structured_output?: OutputSchema | null;
  supports_temperature_override?: boolean | null;
  thinking?: WireAnthropicThinkingConfig | null;
  thinking_budget_tokens?: number | null;
  top_k?: number | null;
  web_search?: unknown;
}

export interface WireProviderTagOpenAi {
  chat_template_kwargs?: unknown;
  frequency_penalty?: number | null;
  presence_penalty?: number | null;
  prompt_cache_enabled?: boolean | null;
  prompt_cache_key?: string | null;
  prompt_cache_options?: WireOpenAiPromptCacheOptions | null;
  prompt_cache_retention?: WireOpenAiPromptCacheRetention | null;
  provider: "open_ai";
  reasoning?: unknown;
  reasoning_context?: WireOpenAiReasoningContext | null;
  reasoning_effort?: WireReasoningEffort | null;
  reasoning_mode?: WireOpenAiReasoningMode | null;
  seed?: number | null;
  store?: boolean | null;
  structured_output?: OutputSchema | null;
  supports_reasoning_override?: boolean | null;
  supports_temperature_override?: boolean | null;
  text_verbosity?: WireOpenAiTextVerbosity | null;
  thinking?: unknown;
  web_search?: unknown;
}

export interface WireProviderTagGemini {
  cached_content_name?: string | null;
  candidate_count?: number | null;
  google_search?: unknown;
  provider: "gemini";
  structured_output?: OutputSchema | null;
  thinking?: WireGeminiThinkingConfig | null;
  thinking_budget?: number | null;
  thinking_level?: WireGeminiThinkingLevel | null;
  top_k?: number | null;
  top_p?: number | null;
}

export interface WireProviderTagUnknown {
  bag: StructuredProviderExtension;
  provider: "unknown";
}

export type WireProviderTag = WireProviderTagAnthropic | WireProviderTagOpenAi | WireProviderTagGemini | WireProviderTagUnknown;

export type WireReasoningEffort = "none" | "low" | "medium" | "high" | "xhigh" | "max";

export type WireReasoningMode = "emit" | "silent" | "off";

export interface WireResolvedToolAccessPolicyAllowList {
  type: "allow_list";
  value: string[];
}

export interface WireResolvedToolAccessPolicyDenyList {
  type: "deny_list";
  value: string[];
}

export interface WireResolvedToolAccessPolicyReadOnly {
  type: "read_only";
}

export interface WireResolvedToolAccessPolicyConstraints {
  type: "constraints";
  value: WireToolAccessConstraint[];
}

export type WireResolvedToolAccessPolicy = WireResolvedToolAccessPolicyAllowList | WireResolvedToolAccessPolicyDenyList | WireResolvedToolAccessPolicyReadOnly | WireResolvedToolAccessPolicyConstraints;

export interface WireToolAccessConstraintAllowNames {
  type: "allow_names";
  value: string[];
}

export interface WireToolAccessConstraintDenyNames {
  type: "deny_names";
  value: string[];
}

export interface WireToolAccessConstraintReadOnly {
  type: "read_only";
}

export type WireToolAccessConstraint = WireToolAccessConstraintAllowNames | WireToolAccessConstraintDenyNames | WireToolAccessConstraintReadOnly;

export type AttentionDelegatedAuthority = "add_evidence" | "close_own_review_item" | "request_closure" | "close_if_policy_allows";

export type AttentionContinuityVerdict = "carried" | "not_carried" | "store_written_past" | "announcement_outstanding" | string;

export interface AttentionContinuityViewNoHead {
  continuity: "no_head";
}

export interface AttentionContinuityViewRead {
  continuity: "read";
  enrolled: boolean;
  ledger_epoch: number;
  ledger_resolutions: number;
  ledger_starts: number;
  verdict: AttentionContinuityVerdict;
  witness: AttentionWitnessView;
}

export interface AttentionContinuityViewUnanswered {
  continuity: "unanswered";
}

/** The variants this SDK knows. A later host may send another: its parser keeps an object whose tag it does not know as it came. */
export type AttentionContinuityView = AttentionContinuityViewNoHead | AttentionContinuityViewRead | AttentionContinuityViewUnanswered;

export type AttentionLedgerEvidence = "carried" | "not_carried" | "not_judged" | string;

export interface AttentionWitnessViewNotHeld {
  witness: "not_held";
}

export interface AttentionWitnessViewHeld {
  epoch: number;
  names_ledger: boolean;
  resolutions: number;
  starts: number;
  witness: "held";
}

/** The variants this SDK knows. A later host may send another: its parser keeps an object whose tag it does not know as it came. */
export type AttentionWitnessView = AttentionWitnessViewNotHeld | AttentionWitnessViewHeld;

export interface AttentionMarkedByViewNotMarked {
  writer: "not_marked";
}

export interface AttentionMarkedByViewMember {
  owner: WorkOwnerKey;
  writer: "member";
}

export interface AttentionMarkedByViewHostOperator {
  principal: string;
  writer: "host_operator";
}

/** The variants this SDK knows. A later host may send another: its parser keeps an object whose tag it does not know as it came. */
export type AttentionMarkedByView = AttentionMarkedByViewNotMarked | AttentionMarkedByViewMember | AttentionMarkedByViewHostOperator;

export interface AttentionStartPassNotRun {
  pass: "not_run";
  reason: AttentionStartPassNotRunReason;
}

export interface AttentionStartPassInProgress {
  pass: "in_progress";
  pass_id: string;
  started_at: string;
}

export interface AttentionStartPassComplete {
  decision: AttentionStartPassDecision;
  ended_at: string;
  pass: "complete";
  pass_id: string;
  started_at: string;
}

export interface AttentionStartPassUnanswered {
  pass: "unanswered";
}

/** The variants this SDK knows. A later host may send another: its parser keeps an object whose tag it does not know as it came. */
export type AttentionStartPass = AttentionStartPassNotRun | AttentionStartPassInProgress | AttentionStartPassComplete | AttentionStartPassUnanswered;

export interface AttentionStartPassDecisionNotAsked {
  kind: "not_asked";
}

export interface AttentionStartPassDecisionOptedOut {
  kind: "opted_out";
}

export interface AttentionStartPassDecisionHandedOver {
  kind: "handed_over";
  starts: number;
}

export interface AttentionStartPassDecisionHandOverRefused {
  kind: "hand_over_refused";
  starts: number;
  withdrawn: boolean;
}

export interface AttentionStartPassDecisionHandOverFailed {
  kind: "hand_over_failed";
  starts: number;
}

export interface AttentionStartPassDecisionUpToDate {
  kind: "up_to_date";
}

export interface AttentionStartPassDecisionAlreadyStarted {
  kind: "already_started";
  starts?: number | null;
}

export interface AttentionStartPassDecisionClaimLost {
  kind: "claim_lost";
}

export interface AttentionStartPassDecisionNotActive {
  kind: "not_active";
}

export interface AttentionStartPassDecisionNoRecord {
  kind: "no_record";
}

export interface AttentionStartPassDecisionUntrusted {
  kind: "untrusted";
}

export interface AttentionStartPassDecisionUnresolved {
  kind: "unresolved";
}

export interface AttentionStartPassDecisionEndedIncomplete {
  kind: "ended_incomplete";
}

export interface AttentionStartPassDecisionOfferRefused {
  kind: "offer_refused";
}

export interface AttentionStartPassDecisionExchangeLimit {
  kind: "exchange_limit";
  limit: number;
  starts: number;
}

export interface AttentionStartPassDecisionContinuityNotCarried {
  kind: "continuity_not_carried";
}

export interface AttentionStartPassDecisionStoreWrittenPastTheLedger {
  kind: "store_written_past_the_ledger";
}

export interface AttentionStartPassDecisionNoLedger {
  kind: "no_ledger";
}

export interface AttentionStartPassDecisionUnknownLedgerVersion {
  kind: "unknown_ledger_version";
  version: number;
}

export interface AttentionStartPassDecisionUnreadableRow {
  kind: "unreadable_row";
}

export interface AttentionStartPassDecisionStaleRow {
  kind: "stale_row";
}

export interface AttentionStartPassDecisionContinuityWitnessFailed {
  kind: "continuity_witness_failed";
}

export interface AttentionStartPassDecisionWitnessNotHeld {
  kind: "witness_not_held";
}

export interface AttentionStartPassDecisionCommitNotKnown {
  kind: "commit_not_known";
}

export interface AttentionStartPassDecisionStoreError {
  kind: "store_error";
}

/** The variants this SDK knows. A later host may send another: its parser keeps an object whose tag it does not know as it came. */
export type AttentionStartPassDecision = AttentionStartPassDecisionNotAsked | AttentionStartPassDecisionOptedOut | AttentionStartPassDecisionHandedOver | AttentionStartPassDecisionHandOverRefused | AttentionStartPassDecisionHandOverFailed | AttentionStartPassDecisionUpToDate | AttentionStartPassDecisionAlreadyStarted | AttentionStartPassDecisionClaimLost | AttentionStartPassDecisionNotActive | AttentionStartPassDecisionNoRecord | AttentionStartPassDecisionUntrusted | AttentionStartPassDecisionUnresolved | AttentionStartPassDecisionEndedIncomplete | AttentionStartPassDecisionOfferRefused | AttentionStartPassDecisionExchangeLimit | AttentionStartPassDecisionContinuityNotCarried | AttentionStartPassDecisionStoreWrittenPastTheLedger | AttentionStartPassDecisionNoLedger | AttentionStartPassDecisionUnknownLedgerVersion | AttentionStartPassDecisionUnreadableRow | AttentionStartPassDecisionStaleRow | AttentionStartPassDecisionContinuityWitnessFailed | AttentionStartPassDecisionWitnessNotHeld | AttentionStartPassDecisionCommitNotKnown | AttentionStartPassDecisionStoreError;

export type AttentionStartPassNotRunReason = "no_pass_began" | "host_does_not_act" | string;

export type AttentionTurnStarts = "opted_out" | "opted_in" | "not_active" | "unanswered" | string;

export type AttentionWeighingRecordValue = "no_record" | "never_weighed" | "baselined" | "weighed" | "started" | "unresolved" | "ended_incomplete" | string;

export type AttentionWeighingVerdictValue = "no_record" | "owed" | "up_to_date" | "not_active" | "started" | "claim_lost" | "claim_changed" | "untrusted" | "unresolved" | "opted_out" | "continuity_not_carried" | "ended_incomplete" | string;

export interface AttentionWeighingViewNoLedger {
  ledger: "no_ledger";
}

export interface AttentionWeighingViewUnknownLedgerVersion {
  ledger: "unknown_ledger_version";
  version: number;
}

export interface AttentionWeighingViewEarlierLedgerVersion {
  ledger: "earlier_ledger_version";
  version: number;
}

export interface AttentionWeighingViewUnreadableLedger {
  ledger: "unreadable_ledger";
}

export interface AttentionWeighingViewNoRow {
  ledger: "no_row";
}

export interface AttentionWeighingViewUnreadableRow {
  ledger: "unreadable_row";
}

export interface AttentionWeighingViewRow {
  evidence: AttentionLedgerEvidence;
  incomplete_end_starts: number;
  item_revision: number;
  ledger: "row";
  marked_by: AttentionMarkedByView;
  marked_item_revision: number;
  reconciliations: AttentionReconciliationView[];
  record: AttentionWeighingRecordValue;
  row_revision: number;
  started_claimed_at_utc_ms: number;
  started_over_item_revision: number;
  started_over_record: AttentionWeighingRecordValue;
  starts: number;
  verdict: AttentionWeighingVerdictValue;
}

export interface AttentionWeighingViewUnanswered {
  ledger: "unanswered";
}

/** The variants this SDK knows. A later host may send another: its parser keeps an object whose tag it does not know as it came. */
export type AttentionWeighingView = AttentionWeighingViewNoLedger | AttentionWeighingViewUnknownLedgerVersion | AttentionWeighingViewEarlierLedgerVersion | AttentionWeighingViewUnreadableLedger | AttentionWeighingViewNoRow | AttentionWeighingViewUnreadableRow | AttentionWeighingViewRow | AttentionWeighingViewUnanswered;

export interface GoalAttentionTargetSession {
  kind: "session";
  session_id: string;
}

export interface GoalAttentionTargetOwner {
  kind: "owner";
  owner_key: WorkOwnerKey;
}

export type GoalAttentionTarget = GoalAttentionTargetSession | GoalAttentionTargetOwner;

export type WorkAttentionMode = "pursue" | "coordinate" | "review" | "falsify" | "judge" | "observe";

export interface WorkAttentionStatusActive {
  state: "active";
}

export interface WorkAttentionStatusPaused {
  state: "paused";
  until?: string | null;
}

export interface WorkAttentionStatusSuperseded {
  state: "superseded";
}

export interface WorkAttentionStatusStopped {
  state: "stopped";
}

export type WorkAttentionStatus = WorkAttentionStatusActive | WorkAttentionStatusPaused | WorkAttentionStatusSuperseded | WorkAttentionStatusStopped;

export interface WorkAttentionTargetSession {
  kind: "session";
  session_id: string;
}

export interface WorkAttentionTargetLoweredOwner {
  kind: "lowered_owner";
  owner_key: WorkOwnerKey;
}

export type WorkAttentionTarget = WorkAttentionTargetSession | WorkAttentionTargetLoweredOwner;

export interface WorkCompletionPolicySelfAttest {
  kind: "self_attest";
}

export interface WorkCompletionPolicyHostConfirmed {
  kind: "host_confirmed";
}

export interface WorkCompletionPolicyPrincipalConfirmed {
  kind: "principal_confirmed";
}

export interface WorkCompletionPolicySupervisor {
  kind: "supervisor";
  owner_key: WorkOwnerKey;
}

export interface WorkCompletionPolicyReviewerQuorum {
  kind: "reviewer_quorum";
  threshold: number;
}

export type WorkCompletionPolicy = WorkCompletionPolicySelfAttest | WorkCompletionPolicyHostConfirmed | WorkCompletionPolicyPrincipalConfirmed | WorkCompletionPolicySupervisor | WorkCompletionPolicyReviewerQuorum;

export type WorkCounterpartPartyRef = string;

export type WorkEdgeKind = "blocks" | "parent" | "related" | "supersedes" | "derived_from";

export type WorkEvidenceKind = "host_confirmation" | "principal_confirmation" | "supervisor_confirmation" | "reviewer_confirmation" | "self_attest";

export type WorkExchangeId = string;

export type WorkGraphEventKind = "created" | "updated" | "readiness_observed" | "claimed" | "released" | "blocked" | "unblocked" | "closed" | "linked" | "evidence_added" | "attention_created" | "attention_updated" | "execution_bound" | "execution_transitioned";

export interface WireWorkOrderRefusalActorRequired {
  code: "actor_required";
}

export interface WireWorkOrderRefusalNotIntendedAcceptor {
  code: "not_intended_acceptor";
}

export interface WireWorkOrderRefusalNotOfferer {
  code: "not_offerer";
}

export interface WireWorkOrderRefusalNotHolder {
  code: "not_holder";
  holder: WorkOrderParty;
  order_id: string;
}

export interface WireWorkOrderRefusalStaleOrderVersion {
  code: "stale_order_version";
  current: number;
  expected: number;
  order_id: string;
}

export interface WireWorkOrderRefusalOrderStateMismatch {
  code: "order_state_mismatch";
  holder?: WorkOrderParty | null;
  order_id: string;
  state: WorkOrderState;
  version: number;
}

export interface WireWorkOrderRefusalOfferExpired {
  code: "offer_expired";
  expired_at: string;
  order_id: string;
}

export interface WireWorkOrderRefusalItemRevisionMoved {
  code: "item_revision_moved";
  current: number;
  item_id: string;
  pinned: number;
}

export interface WireWorkOrderRefusalOldOwnerMismatch {
  code: "old_owner_mismatch";
  item_id: string;
}

export interface WireWorkOrderRefusalOldOwnerLeaseExpired {
  code: "old_owner_lease_expired";
  item_id: string;
}

export interface WireWorkOrderRefusalItemNotTransferable {
  code: "item_not_transferable";
  item_id: string;
  status: WorkStatus;
}

export interface WireWorkOrderRefusalAcceptorNotSeated {
  code: "acceptor_not_seated";
}

export interface WireWorkOrderRefusalParentNotHeld {
  code: "parent_not_held";
  item_id: string;
}

export interface WireWorkOrderRefusalOrderPending {
  code: "order_pending";
  item_id: string;
  order_id: string;
}

export interface WireWorkOrderRefusalOrderHeld {
  code: "order_held";
  item_id: string;
  order_id: string;
}

export interface WireWorkOrderRefusalOrderCloseRequired {
  code: "order_close_required";
  item_id: string;
  order_id: string;
}

export interface WireWorkOrderRefusalEvidenceRequired {
  code: "evidence_required";
}

export interface WireWorkOrderRefusalEvidenceUnknown {
  code: "evidence_unknown";
  evidence_id: string;
}

export interface WireWorkOrderRefusalAttentionTargetOccupied {
  code: "attention_target_occupied";
}

export interface WireWorkOrderRefusalAuthorityNotLive {
  code: "authority_not_live";
}

export interface WireWorkOrderRefusalAuthorityFenceUnsupported {
  code: "authority_fence_unsupported";
}

export interface WireWorkOrderRefusalProtocolUnsupported {
  code: "protocol_unsupported";
  offered: number;
  supported: number;
}

export interface WireWorkOrderRefusalCustodyStaysLocal {
  code: "custody_stays_local";
}

export interface WireWorkOrderRefusalCounterpartDecides {
  code: "counterpart_decides";
  order_id: string;
}

export interface WireWorkOrderRefusalOrderNotFound {
  code: "order_not_found";
  order_id: string;
}

export interface WireWorkOrderRefusalOperationNotServed {
  code: "operation_not_served";
  operation: "offer_transfer" | "offer_assign" | "accept" | "decline" | "withdraw" | "close" | "sever";
}

export interface WireWorkOrderRefusalAuthorityNotKnown {
  code: "authority_not_known";
}

export type WireWorkOrderRefusal = WireWorkOrderRefusalActorRequired | WireWorkOrderRefusalNotIntendedAcceptor | WireWorkOrderRefusalNotOfferer | WireWorkOrderRefusalNotHolder | WireWorkOrderRefusalStaleOrderVersion | WireWorkOrderRefusalOrderStateMismatch | WireWorkOrderRefusalOfferExpired | WireWorkOrderRefusalItemRevisionMoved | WireWorkOrderRefusalOldOwnerMismatch | WireWorkOrderRefusalOldOwnerLeaseExpired | WireWorkOrderRefusalItemNotTransferable | WireWorkOrderRefusalAcceptorNotSeated | WireWorkOrderRefusalParentNotHeld | WireWorkOrderRefusalOrderPending | WireWorkOrderRefusalOrderHeld | WireWorkOrderRefusalOrderCloseRequired | WireWorkOrderRefusalEvidenceRequired | WireWorkOrderRefusalEvidenceUnknown | WireWorkOrderRefusalAttentionTargetOccupied | WireWorkOrderRefusalAuthorityNotLive | WireWorkOrderRefusalAuthorityFenceUnsupported | WireWorkOrderRefusalProtocolUnsupported | WireWorkOrderRefusalCustodyStaysLocal | WireWorkOrderRefusalCounterpartDecides | WireWorkOrderRefusalOrderNotFound | WireWorkOrderRefusalOperationNotServed | WireWorkOrderRefusalAuthorityNotKnown;

export type WorkOrderCarried = "carried" | "not_yet" | "not_known";

export interface WorkOrderDesignationLocal {
  key: WorkOwnerKey;
  kind: "local";
}

export interface WorkOrderDesignationCounterpart {
  exchange: WorkExchangeId;
  kind: "counterpart";
  party_ref: WorkCounterpartPartyRef;
}

export type WorkOrderDesignation = WorkOrderDesignationLocal | WorkOrderDesignationCounterpart;

export type WorkOrderEventKind = "offered" | "accepted" | "declined" | "withdrawn" | "superseded" | "expired" | "closed" | "lapsed" | "severed" | "take_back_requested";

export type WorkOrderKind = "transfer" | "assign";

export interface WorkOrderPartyLocal {
  key: WorkOwnerKey;
  kind: "local";
  seat?: WorkMemberSeat | null;
}

export interface WorkOrderPartyCounterpart {
  exchange: WorkExchangeId;
  generation: number;
  kind: "counterpart";
  party_ref: WorkCounterpartPartyRef;
}

export type WorkOrderParty = WorkOrderPartyLocal | WorkOrderPartyCounterpart;

export type WorkOrderRole = "acceptor" | "offerer" | "holder";

export type WorkOrderStanding = "current" | "offer_expired_unobserved" | "holder_lapsed_unobserved" | "item_ended_unobserved" | "not_classified";

export type WorkOrderState = "offered" | "accepted" | "declined" | "withdrawn" | "superseded" | "expired" | "closed" | "lapsed" | "severed";

export type WorkOwnerKind = "principal" | "agent" | "session" | "mob" | "label";

export type WorkStatus = "open" | "in_progress" | "blocked" | "completed" | "cancelled" | "failed";

export interface WireWorkRegisterRefusalActorRequired {
  code: "actor_required";
}

export interface WireWorkRegisterRefusalResponsibilityNotFound {
  code: "responsibility_not_found";
}

export interface WireWorkRegisterRefusalResponsibilityExists {
  code: "responsibility_exists";
}

export interface WireWorkRegisterRefusalWorkNotHeld {
  code: "work_not_held";
}

export interface WireWorkRegisterRefusalNotAChild {
  code: "not_a_child";
}

export interface WireWorkRegisterRefusalNotResponsible {
  code: "not_responsible";
}

export interface WireWorkRegisterRefusalParticipantNotSeated {
  code: "participant_not_seated";
}

export interface WireWorkRegisterRefusalParticipantExists {
  code: "participant_exists";
}

export interface WireWorkRegisterRefusalProposalNotFound {
  code: "proposal_not_found";
}

export interface WireWorkRegisterRefusalProposalNotOpen {
  code: "proposal_not_open";
}

export interface WireWorkRegisterRefusalNotTheDecider {
  code: "not_the_decider";
}

export interface WireWorkRegisterRefusalOutsideDeciderScope {
  code: "outside_decider_scope";
}

export interface WireWorkRegisterRefusalWorkNotUnderResponsibility {
  code: "work_not_under_responsibility";
}

export interface WireWorkRegisterRefusalRulingNotOperative {
  code: "ruling_not_operative";
}

export interface WireWorkRegisterRefusalStaleRegisterVersion {
  code: "stale_register_version";
  current: number;
  expected: number;
}

export interface WireWorkRegisterRefusalNotTheSuccessor {
  code: "not_the_successor";
}

export interface WireWorkRegisterRefusalAuthorityNotLive {
  code: "authority_not_live";
}

export interface WireWorkRegisterRefusalAuthorityNotKnown {
  code: "authority_not_known";
}

export interface WireWorkRegisterRefusalReplacementTooNarrow {
  code: "replacement_too_narrow";
}

export type WireWorkRegisterRefusal = WireWorkRegisterRefusalActorRequired | WireWorkRegisterRefusalResponsibilityNotFound | WireWorkRegisterRefusalResponsibilityExists | WireWorkRegisterRefusalWorkNotHeld | WireWorkRegisterRefusalNotAChild | WireWorkRegisterRefusalNotResponsible | WireWorkRegisterRefusalParticipantNotSeated | WireWorkRegisterRefusalParticipantExists | WireWorkRegisterRefusalProposalNotFound | WireWorkRegisterRefusalProposalNotOpen | WireWorkRegisterRefusalNotTheDecider | WireWorkRegisterRefusalOutsideDeciderScope | WireWorkRegisterRefusalWorkNotUnderResponsibility | WireWorkRegisterRefusalRulingNotOperative | WireWorkRegisterRefusalStaleRegisterVersion | WireWorkRegisterRefusalNotTheSuccessor | WireWorkRegisterRefusalAuthorityNotLive | WireWorkRegisterRefusalAuthorityNotKnown | WireWorkRegisterRefusalReplacementTooNarrow;

export type WorkActorSource = "mob_member" | "host_principal" | "counterpart";

export interface WorkGrantSourceHostDeclaration {
  kind: "host_declaration";
  reference: string;
}

export interface WorkGrantSourcePrincipal {
  key: WorkOwnerKey;
  kind: "principal";
}

export interface WorkGrantSourceHostDeclarationWithTerms {
  kind: "host_declaration_with_terms";
  reference: string;
  terms: WorkDecisionTerms;
}

export interface WorkGrantSourcePrincipalWithTerms {
  key: WorkOwnerKey;
  kind: "principal_with_terms";
  terms: WorkDecisionTerms;
}

export type WorkGrantSource = WorkGrantSourceHostDeclaration | WorkGrantSourcePrincipal | WorkGrantSourceHostDeclarationWithTerms | WorkGrantSourcePrincipalWithTerms;

export type WorkParticipantRole = "consulted" | "informed";

export type WorkProposalState = "open" | "ruled";

export type WorkRegisterRole = "responsible" | "decider" | "consulted" | "informed";

export type WorkRegisterStep = "open" | "delegate" | "name" | "bind_decider" | "propose" | "answer" | "rule" | "take_over" | "revoke" | "delete" | "spend";

export type WorkAdmissionKey = string;

export type WorkResponsibilityState = "held";

export type WorkRulingState = "operative" | "superseded" | "revoked" | "spent" | "deleted";

export type WorkVerdict = "approved" | "rejected";

export type WorkDecisionStrength = "preference" | "request" | "requirement" | "prohibition" | "permission" | "uncertain";

export type WorkDecisionCertainty = "high" | "medium" | "low";

export type WorkDecisionDuration = "once" | "standing" | "unspecified";

export type WorkDecisionTopic = string;

export type WorkDecisionScope = WorkDecisionTopic[];

export type WorkGrantRef = string;

export type WorkProposalId = string;

export type WorkResponsibilityId = string;

export type WorkRulingId = string;

export type WorkDecisionSubjectId = string;

export interface WorkDecisionSubjectAgent {
  id: WorkDecisionSubjectId;
  kind: "agent";
}

export interface WorkDecisionSubjectProfile {
  id: WorkDecisionSubjectId;
  kind: "profile";
}

export interface WorkDecisionSubjectMob {
  id: WorkDecisionSubjectId;
  kind: "mob";
}

export interface WorkDecisionSubjectHousehold {
  id: WorkDecisionSubjectId;
  kind: "household";
}

export interface WorkDecisionSubjectTopic {
  id: WorkDecisionTopic;
  kind: "topic";
}

export type WorkDecisionSubject = WorkDecisionSubjectAgent | WorkDecisionSubjectProfile | WorkDecisionSubjectMob | WorkDecisionSubjectHousehold | WorkDecisionSubjectTopic;

export interface WorkDecisionAuthorityPerson {
  identity: WorkDecisionIdentity;
  kind: "person";
}

export interface WorkDecisionAuthorityHostDeclaration {
  kind: "host_declaration";
}

export interface WorkDecisionAuthorityDelegatedAgent {
  grant_ends_at: string;
  kind: "delegated_agent";
}

export interface WorkDecisionAuthorityAgentConvention {
  kind: "agent_convention";
}

export interface WorkDecisionAuthorityNonDecidingSource {
  kind: "non_deciding_source";
}

export type WorkDecisionAuthority = WorkDecisionAuthorityPerson | WorkDecisionAuthorityHostDeclaration | WorkDecisionAuthorityDelegatedAgent | WorkDecisionAuthorityAgentConvention | WorkDecisionAuthorityNonDecidingSource;

export interface WorkRegisterInputOpen {
  step: "open";
  work_id: string;
}

export interface WorkRegisterInputDelegate {
  child_work_id: string;
  expected_version: number;
  responsibility_id: WorkResponsibilityId;
  step: "delegate";
  to: WorkOrderDesignation;
}

export interface WorkRegisterInputName {
  expected_version: number;
  participant: WorkOrderDesignation;
  responsibility_id: WorkResponsibilityId;
  role: WorkParticipantRole;
  step: "name";
}

export interface WorkRegisterInputBindDecider {
  decider: WorkOrderDesignation;
  expected_version: number;
  responsibility_id: WorkResponsibilityId;
  scope: WorkDecisionScope;
  step: "bind_decider";
}

export interface WorkRegisterInputPropose {
  affects?: string[];
  expected_version: number;
  question: string;
  responsibility_id: WorkResponsibilityId;
  scope: WorkDecisionScope;
  step: "propose";
}

export interface WorkRegisterInputAnswer {
  expected_version: number;
  interpretation?: WorkDecisionInterpretation | null;
  proposal_id: WorkProposalId;
  responsibility_id: WorkResponsibilityId;
  step: "answer";
  text: string;
}

export interface WorkRegisterInputRule {
  exceptions?: WorkRulingException[];
  expected_version: number;
  proposal_id: WorkProposalId;
  reason?: string | null;
  responsibility_id: WorkResponsibilityId;
  statement: string;
  step: "rule";
  supersedes?: WorkRulingId | null;
  verdict: WorkVerdict;
}

export interface WorkRegisterInputTakeOver {
  expected_version: number;
  step: "take_over";
  work_id: string;
}

export interface WorkRegisterInputRevoke {
  expected_version: number;
  reason: string;
  responsibility_id: WorkResponsibilityId;
  ruling_id: WorkRulingId;
  step: "revoke";
}

export interface WorkRegisterInputDelete {
  expected_version: number;
  reason: string;
  responsibility_id: WorkResponsibilityId;
  ruling_id: WorkRulingId;
  step: "delete";
}

export interface WorkRegisterInputSpend {
  action_id: string;
  expected_version: number;
  responsibility_id: WorkResponsibilityId;
  ruling_id: WorkRulingId;
  step: "spend";
}

export type WorkRegisterInput = WorkRegisterInputOpen | WorkRegisterInputDelegate | WorkRegisterInputName | WorkRegisterInputBindDecider | WorkRegisterInputPropose | WorkRegisterInputAnswer | WorkRegisterInputRule | WorkRegisterInputTakeOver | WorkRegisterInputRevoke | WorkRegisterInputDelete | WorkRegisterInputSpend;

export interface WorkRegisterOutcomeCommitted {
  outcome: "committed";
  receipt: WorkRegisterReceipt;
}

export interface WorkRegisterOutcomeReplayed {
  outcome: "replayed";
  receipt: WorkRegisterReceipt;
}

export interface WorkRegisterOutcomeConflict {
  input_key: WorkAdmissionKey;
  outcome: "conflict";
  step: WorkRegisterStep;
}

export type WorkRegisterOutcome = WorkRegisterOutcomeCommitted | WorkRegisterOutcomeReplayed | WorkRegisterOutcomeConflict;

/** A status word: the values listed are the ones this version knows, and a reader keeps any other word as it is. */
export type WorkWaitCondition = "closed" | "evidence" | (string & {});

/** A status word: the values listed are the ones this version knows, and a reader keeps any other word as it is. */
export type WorkWaitEndedBy = "condition_met" | "item_closed_first" | "deadline_passed" | (string & {});

/** A status word: the values listed are the ones this version knows, and a reader keeps any other word as it is. */
export type WorkWaitOn = "item" | "checklist" | (string & {});

/** A status word: the values listed are the ones this version knows, and a reader keeps any other word as it is. */
export type WorkWaitState = "waiting" | "satisfied" | "timed_out" | "item_closed" | (string & {});

/** A status word: the values listed are the ones this version knows, and a reader keeps any other word as it is. */
export type WorkWaitWakeState = "not_owed" | "owed" | "delivered" | "undeliverable" | "owner_not_found" | (string & {});

export const WORK_GRAPH_STATUSES = ["open", "in_progress", "blocked", "completed", "cancelled", "failed"] as const;
export type WorkGraphStatus = typeof WORK_GRAPH_STATUSES[number];

export const WORK_GRAPH_PRIORITIES = ["low", "medium", "high"] as const;
export type WorkGraphPriority = typeof WORK_GRAPH_PRIORITIES[number];

export const WORK_ORDER_STATES = ["offered", "accepted", "declined", "withdrawn", "superseded", "expired", "closed", "lapsed", "severed"] as const;

export const WORK_ORDER_KINDS = ["transfer", "assign"] as const;

export const WORK_ORDER_EVENT_KINDS = ["offered", "accepted", "declined", "withdrawn", "superseded", "expired", "closed", "lapsed", "severed", "take_back_requested"] as const;

export const WORK_ORDER_CARRIED = ["carried", "not_yet", "not_known"] as const;

export const WORK_ORDER_REFUSAL_CODES = ["actor_required", "not_intended_acceptor", "not_offerer", "not_holder", "stale_order_version", "order_state_mismatch", "offer_expired", "item_revision_moved", "old_owner_mismatch", "old_owner_lease_expired", "item_not_transferable", "acceptor_not_seated", "parent_not_held", "order_pending", "order_held", "order_close_required", "evidence_required", "evidence_unknown", "attention_target_occupied", "authority_not_live", "authority_fence_unsupported", "protocol_unsupported", "custody_stays_local", "counterpart_decides", "order_not_found", "operation_not_served", "authority_not_known"] as const;
export type WorkOrderRefusalCode = typeof WORK_ORDER_REFUSAL_CODES[number];

export const WORK_REGISTER_STEPS = ["open", "delegate", "name", "bind_decider", "propose", "answer", "rule", "take_over", "revoke", "delete", "spend"] as const;

export const WORK_REGISTER_ROLES = ["responsible", "decider", "consulted", "informed"] as const;

export const WORK_PARTICIPANT_ROLES = ["consulted", "informed"] as const;

export const WORK_RESPONSIBILITY_STATES = ["held"] as const;

export const WORK_PROPOSAL_STATES = ["open", "ruled"] as const;

export const WORK_RULING_STATES = ["operative", "superseded", "revoked", "spent", "deleted"] as const;

export const WORK_VERDICTS = ["approved", "rejected"] as const;

export const WORK_DECISION_STRENGTHS = ["preference", "request", "requirement", "prohibition", "permission", "uncertain"] as const;

export const WORK_DECISION_CERTAINTIES = ["high", "medium", "low"] as const;

export const WORK_DECISION_DURATIONS = ["once", "standing", "unspecified"] as const;

export const WORK_REGISTER_REFUSAL_CODES = ["actor_required", "responsibility_not_found", "responsibility_exists", "work_not_held", "not_a_child", "not_responsible", "participant_not_seated", "participant_exists", "proposal_not_found", "proposal_not_open", "not_the_decider", "outside_decider_scope", "work_not_under_responsibility", "ruling_not_operative", "stale_register_version", "not_the_successor", "authority_not_live", "authority_not_known", "replacement_too_narrow"] as const;
export type WorkRegisterRefusalCode = typeof WORK_REGISTER_REFUSAL_CODES[number];

export const WORK_GRAPH_EVENT_KINDS = ["created", "updated", "readiness_observed", "claimed", "released", "blocked", "unblocked", "closed", "linked", "evidence_added", "attention_created", "attention_updated", "execution_bound", "execution_transitioned"] as const;

export type McpLiveOperation = "add" | "remove" | "reload";

export type McpLiveOpStatus = "staged" | "applied" | "rejected";

export type McpHttpTransport = "streamable-http" | "sse";

export type MobPeerTarget = { local: string } | { external: WireTrustedPeerSpec };

export type WireRenderClass = "user_prompt" | "peer_message" | "peer_request" | "peer_response" | "external_event" | "flow_step" | "continuation" | "system_notice" | "tool_scope_notice" | "ops_progress";

export type WireRenderSalience = "background" | "normal" | "important" | "urgent";

export type WireRuntimeState = "initializing" | "idle" | "attached" | "running" | "retired" | "stopped" | "destroyed";

export type RealtimeTurningMode = "provider_managed" | "explicit_commit";

export type RealtimeInputKind = "text" | "audio" | "video" | "image";

export type RealtimeOutputKind = "text" | "audio" | "video";

export interface RealtimeInputChunkTextChunk {
  text: string;
  kind: "text_chunk";
}

export interface RealtimeInputChunkAudioChunk {
  channels: number;
  data: string;
  mime_type: string;
  sample_rate_hz: number;
  kind: "audio_chunk";
}

export interface RealtimeInputChunkVideoChunk {
  data: string;
  mime_type: string;
  kind: "video_chunk";
}

export interface RealtimeInputChunkImageChunk {
  data: string;
  idempotency_key: string;
  mime_type: string;
  kind: "image_chunk";
}

export type RealtimeInputChunk = RealtimeInputChunkTextChunk | RealtimeInputChunkAudioChunk | RealtimeInputChunkVideoChunk | RealtimeInputChunkImageChunk;

export type RuntimeAcceptOutcomeType = "accepted" | "deduplicated" | "rejected";

export type WireInputLifecycleState = "accepted" | "queued" | "staged" | "applied" | "applied_pending_consumption" | "consumed" | "superseded" | "coalesced" | "abandoned";

export type WireStopReason = "end_turn" | "tool_use" | "max_tokens" | "stop_sequence" | "content_filter" | "cancelled" | "refusal" | "pause_turn" | "context_window_exceeded";

export type WireToolResultContent = string | WireContentBlock[];

export type WireModelTier = "recommended" | "supported";

export interface CommsCommandInput {
  allow_self_session?: boolean | null;
  blocks?: ContentBlock[] | null;
  body: string;
  handling_mode?: HandlingMode | null;
  kind: "input";
  source?: "tcp" | "uds" | "stdin" | "webhook" | "rpc" | null;
  stream?: "none" | "reserve_interaction" | null;
}

export interface CommsCommandPeerMessage {
  blocks?: ContentBlock[] | null;
  body: string;
  content_taint?: SendTaintOverride | null;
  handling_mode?: HandlingMode | null;
  kind: "peer_message";
  to: PeerId;
}

export interface CommsCommandPeerLifecycle {
  kind: "peer_lifecycle";
  lifecycle_kind: "mob.peer_added" | "mob.peer_retired" | "mob.peer_unwired" | "mob.dismiss" | "mob.kickoff_pending" | "mob.kickoff_starting" | "mob.kickoff_started" | "mob.kickoff_callback_pending" | "mob.kickoff_failed" | "mob.kickoff_cancelled";
  params: CommsPeerLifecycleParams;
  to: PeerId;
}

export interface CommsCommandPeerRequest {
  blocks?: ContentBlock[] | null;
  content_taint?: SendTaintOverride | null;
  handling_mode?: HandlingMode | null;
  intent: CommsPeerRequestIntent;
  kind: "peer_request";
  params: CommsPeerRequestParams;
  stream?: "none" | "reserve_interaction" | null;
  to: PeerId;
}

export interface CommsCommandPeerResponse {
  blocks?: ContentBlock[] | null;
  content_taint?: SendTaintOverride | null;
  handling_mode?: HandlingMode | null;
  in_reply_to: string;
  kind: "peer_response";
  result?: CommsPeerResponseResult | null;
  status: "accepted" | "completed" | "failed";
  to: PeerId;
}

export type CommsCommandRequest = CommsCommandInput | CommsCommandPeerMessage | CommsCommandPeerLifecycle | CommsCommandPeerRequest | CommsCommandPeerResponse;

export type BlobId = string;

export type BridgeBootstrapToken = string;

export interface BridgeCommandBindMember {
  bootstrap_token: BridgeBootstrapToken;
  command: "bind_member";
  epoch: number;
  expected_address: string;
  expected_peer_id: string;
  member: Record<string, unknown>;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandAuthorizeSupervisor {
  command: "authorize_supervisor";
  epoch: number;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandRevokeSupervisor {
  command: "revoke_supervisor";
  epoch: number;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandDeliverMemberInput {
  bounded_result_spec?: Record<string, unknown> | null;
  command: "deliver_member_input";
  content: ContentInput;
  epoch: number;
  expected_member?: BridgeMemberIncarnation | null;
  handling_mode: HandlingMode;
  injected_context?: ContentInput[];
  input_id: string;
  objective_id?: string | null;
  outcome_tracking?: "interaction" | null;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
  system_prompt?: string | null;
  transcript_interaction_id?: string | null;
  transient_turn_context?: string | null;
  turn?: BridgeTurnDirective | null;
}

export interface BridgeCommandObserveMember {
  command: "observe_member";
  epoch: number;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandInterruptMember {
  command: "interrupt_member";
  epoch: number;
  expected_member?: BridgeMemberIncarnation | null;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandHardCancelMember {
  command: "hard_cancel_member";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  expected_run_id: RunId;
  operation_id: OperationId;
  protocol_version: BridgeProtocolVersion;
  reason: string;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandCancelTrackedMemberInput {
  command: "cancel_tracked_member_input";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  input_id: string;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandStopMemberRun {
  command: "stop_member_run";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  expected_run_id: RunId;
  operation_id: OperationId;
  protocol_version: BridgeProtocolVersion;
  reason: string;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandHoldRunStarts {
  cancel_current_run?: boolean;
  command: "hold_run_starts";
  epoch: number;
  expected_member?: BridgeMemberIncarnation | null;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandReleaseRunStarts {
  command: "release_run_starts";
  epoch: number;
  expected_member?: BridgeMemberIncarnation | null;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandRetireMember {
  command: "retire_member";
  epoch: number;
  member_fence: Record<string, unknown>;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandDestroyMember {
  command: "destroy_member";
  epoch: number;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandWireMember {
  command: "wire_member";
  epoch: number;
  mob_peer_overlay?: BridgeMobPeerOverlayHandoff | null;
  peer_spec: BridgePeerSpec;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandUnwireMember {
  command: "unwire_member";
  epoch: number;
  mob_peer_overlay?: BridgeMobPeerOverlayHandoff | null;
  peer_spec: BridgePeerSpec;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandDeclareMemberOutboundTaint {
  command: "declare_member_outbound_taint";
  epoch: number;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
  taint?: SenderContentTaint | null;
  target?: BridgeOutboundTaintTarget | null;
}

export interface BridgeCommandReadMemberHistory {
  command: "read_member_history";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  from_index?: number | null;
  limit?: number | null;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandPollMemberEvents {
  command: "poll_member_events";
  cursor: BridgeEventCursor;
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  max?: number | null;
  max_outcomes?: number | null;
  outcome_acks?: BridgeTurnOutcomeAck[];
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
  wait_ms?: number | null;
}

export interface BridgeCommandOpenMemberLiveChannel {
  command: "open_member_live_channel";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
  transport?: LiveOpenTransport | null;
  turning_mode?: RealtimeTurningMode | null;
}

export interface BridgeCommandCloseMemberLiveChannel {
  channel_id: string;
  command: "close_member_live_channel";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandMemberLiveChannelStatus {
  channel_id?: string | null;
  command: "member_live_channel_status";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandControlMemberLiveChannel {
  channel_id: string;
  command: "control_member_live_channel";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
  verb: BridgeLiveControlVerb;
}

export interface BridgeCommandBindHost {
  binding_generation: number;
  bootstrap_proof: string;
  command: "bind_host";
  delegated_bootstrap_proof?: string | null;
  epoch: number;
  expected_address: string;
  expected_host_peer_id: string;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  required_capabilities: BridgeHostCapabilityRequirements;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandRebindHost {
  binding_generation: number;
  command: "rebind_host";
  epoch: number;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  required_capabilities: BridgeHostCapabilityRequirements;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandRevokeHost {
  binding_generation: number;
  command: "revoke_host";
  epoch: number;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandMaterializeMember {
  binding_generation: number;
  command: "materialize_member";
  epoch: number;
  fence_token: number;
  forked_participant_attachment?: Record<string, unknown> | null;
  generation: number;
  instruction_target?: Record<string, unknown> | null;
  launch: { mode: "fresh" } | Record<string, unknown>;
  prompt_context_fork?: Record<string, unknown> | null;
  protocol_version: BridgeProtocolVersion;
  report_adopted_first_turn?: boolean;
  spec: Record<string, unknown>;
  spec_digest: string;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandReleaseMember {
  agent_identity: string;
  binding_generation: number;
  command: "release_member";
  epoch: number;
  fence_token: number;
  generation: number;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandInstallPeerTrust {
  agent_identity: string;
  binding_generation: number;
  command: "install_peer_trust";
  epoch: number;
  mob_id: string;
  peer: BridgePeerSpec;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandRemovePeerTrust {
  agent_identity: string;
  binding_generation: number;
  command: "remove_peer_trust";
  epoch: number;
  mob_id: string;
  peer: BridgePeerSpec;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandHostStatus {
  binding_generation: number;
  command: "host_status";
  epoch: number;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandIssueHostBindingDescriptor {
  binding_generation: number;
  command: "issue_host_binding_descriptor";
  epoch: number;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
  target_mob_id: string;
  target_supervisor: BridgePeerSpec;
}

export interface BridgeCommandMemberOperatorRequest {
  agent_identity: string;
  command: "member_operator_request";
  op: Record<string, unknown> | { op: "list_members" } | { op: "mob_list_flows" };
  protocol_version: BridgeProtocolVersion;
  request_id: string;
  requester_fence_token: number;
  requester_generation: number;
  requester_host_binding_generation: number;
  requester_host_id: string;
  requester_member_session_id: string;
}

export interface BridgeCommandObserveSupervisorRotation {
  command: "observe_supervisor_rotation";
  hold_until_terminal_ms?: number | null;
  observer: BridgePeerSpec;
  observer_epoch: number;
  operation_id: string;
  protocol_version: BridgeProtocolVersion;
}

export interface BridgeCommandCreateForkedParticipant {
  binding_generation: number;
  command: "create_forked_participant";
  epoch: number;
  inherited_instructions?: "require_explicit_activation" | "reactivate_inherited" | "refuse" | null;
  prefix_message_count?: number | null;
  protocol_version: BridgeProtocolVersion;
  request_id: string;
  reuse: { kind: "one_shot" } | Record<string, unknown>;
  scope: "invoke" | "observe" | "invoke_and_observe";
  source_member: BridgeMemberIncarnation;
  supervisor: BridgePeerSpec;
  ttl_millis: number;
}

export interface BridgeCommandRevokeForkedParticipant {
  binding_generation: number;
  capability: Record<string, unknown>;
  command: "revoke_forked_participant";
  epoch: number;
  protocol_version: BridgeProtocolVersion;
  source_member: BridgeMemberIncarnation;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandHostFeatures {
  binding_generation: number;
  command: "host_features";
  epoch: number;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandReadMemberVisibleTools {
  command: "read_member_visible_tools";
  epoch: number;
  expected_member: BridgeMemberIncarnation;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandRecordMemberInstructionTarget {
  binding_generation: number;
  command: "record_member_instruction_target";
  epoch: number;
  member: BridgeMemberIncarnation;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
  target: Record<string, unknown>;
}

export interface BridgeCommandReleaseMemberInstructionTarget {
  agent_identity: string;
  binding_generation: number;
  command: "release_member_instruction_target";
  epoch: number;
  member_session_id: string;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export interface BridgeCommandQuiesceMember {
  agent_identity: string;
  binding_generation: number;
  command: "quiesce_member";
  epoch: number;
  fence_token: number;
  generation: number;
  mob_id: string;
  protocol_version: BridgeProtocolVersion;
  supervisor: BridgePeerSpec;
}

export type BridgeCommand = BridgeCommandBindMember | BridgeCommandAuthorizeSupervisor | BridgeCommandRevokeSupervisor | BridgeCommandDeliverMemberInput | BridgeCommandObserveMember | BridgeCommandInterruptMember | BridgeCommandHardCancelMember | BridgeCommandCancelTrackedMemberInput | BridgeCommandStopMemberRun | BridgeCommandHoldRunStarts | BridgeCommandReleaseRunStarts | BridgeCommandRetireMember | BridgeCommandDestroyMember | BridgeCommandWireMember | BridgeCommandUnwireMember | BridgeCommandDeclareMemberOutboundTaint | BridgeCommandReadMemberHistory | BridgeCommandPollMemberEvents | BridgeCommandOpenMemberLiveChannel | BridgeCommandCloseMemberLiveChannel | BridgeCommandMemberLiveChannelStatus | BridgeCommandControlMemberLiveChannel | BridgeCommandBindHost | BridgeCommandRebindHost | BridgeCommandRevokeHost | BridgeCommandMaterializeMember | BridgeCommandReleaseMember | BridgeCommandInstallPeerTrust | BridgeCommandRemovePeerTrust | BridgeCommandHostStatus | BridgeCommandIssueHostBindingDescriptor | BridgeCommandMemberOperatorRequest | BridgeCommandObserveSupervisorRotation | BridgeCommandCreateForkedParticipant | BridgeCommandRevokeForkedParticipant | BridgeCommandHostFeatures | BridgeCommandReadMemberVisibleTools | BridgeCommandRecordMemberInstructionTarget | BridgeCommandReleaseMemberInstructionTarget | BridgeCommandQuiesceMember;

export interface BridgeDeliveryOutcomeAccepted {
  outcome: "accepted";
}

export interface BridgeDeliveryOutcomeDeduplicated {
  existing_input_id: string;
  outcome: "deduplicated";
}

export interface BridgeDeliveryOutcomeRejected {
  cause: BridgeDeliveryRejectionCause;
  outcome: "rejected";
  reason: string;
}

export type BridgeDeliveryOutcome = BridgeDeliveryOutcomeAccepted | BridgeDeliveryOutcomeDeduplicated | BridgeDeliveryOutcomeRejected;

export interface BridgeDeliveryRejectionCauseNotReady {
  kind: "not_ready";
  state: BridgeMemberRuntimeState;
}

export interface BridgeDeliveryRejectionCauseDurabilityViolation {
  detail: string;
  kind: "durability_violation";
}

export interface BridgeDeliveryRejectionCausePeerHandlingModeInvalid {
  detail: string;
  kind: "peer_handling_mode_invalid";
}

export interface BridgeDeliveryRejectionCauseInternal {
  detail: string;
  kind: "internal";
}

export interface BridgeDeliveryRejectionCauseTurnDirectiveUnsupported {
  detail: string;
  kind: "turn_directive_unsupported";
}

export interface BridgeDeliveryRejectionCauseOutcomeJournalFull {
  kind: "outcome_journal_full";
  limit: number;
  retained: number;
}

export interface BridgeDeliveryRejectionCauseStaleMemberIncarnation {
  current: BridgeMemberIncarnation;
  kind: "stale_member_incarnation";
}

export interface BridgeDeliveryRejectionCauseStaleMemberResidency {
  current?: BridgeMemberIncarnation | null;
  expected: BridgeMemberIncarnation;
  kind: "stale_member_residency";
}

export type BridgeDeliveryRejectionCause = BridgeDeliveryRejectionCauseNotReady | BridgeDeliveryRejectionCauseDurabilityViolation | BridgeDeliveryRejectionCausePeerHandlingModeInvalid | BridgeDeliveryRejectionCauseInternal | BridgeDeliveryRejectionCauseTurnDirectiveUnsupported | BridgeDeliveryRejectionCauseOutcomeJournalFull | BridgeDeliveryRejectionCauseStaleMemberIncarnation | BridgeDeliveryRejectionCauseStaleMemberResidency;

export type BridgeMemberRuntimeState = "initializing" | "idle" | "attached" | "running" | "retired" | "stopped" | "destroyed";

export type BridgePeerConnectivity = "reachable" | "unreachable" | "unknown";

export type BridgeProtocolVersion = number;

export interface BridgeRejectionCauseStaleCursorPayload {
  generation: number;
  watermark: number;
}

export interface BridgeRejectionCauseStaleCursor {
  stale_cursor: BridgeRejectionCauseStaleCursorPayload;
}

export interface BridgeRejectionCauseOversizedEventPayload {
  durable_seq: number;
  encoded_bytes: number;
  generation: number;
  max_bytes: number;
  next_seq: number;
}

export interface BridgeRejectionCauseOversizedEvent {
  oversized_event: BridgeRejectionCauseOversizedEventPayload;
}

export interface BridgeRejectionCauseHistoryRowTooLargePayload {
  encoded_bytes: number;
  index: number;
  max_bytes: number;
}

export interface BridgeRejectionCauseHistoryRowTooLarge {
  history_row_too_large: BridgeRejectionCauseHistoryRowTooLargePayload;
}

export interface BridgeRejectionCauseRuntimeRetirementInProgressPayload {
  stage: string;
}

export interface BridgeRejectionCauseRuntimeRetirementInProgress {
  runtime_retirement_in_progress: BridgeRejectionCauseRuntimeRetirementInProgressPayload;
}

export interface BridgeRejectionCauseScopeDeniedPayload {
  presented: WireControlScope[];
  required: WireControlScope;
}

export interface BridgeRejectionCauseScopeDenied {
  scope_denied: BridgeRejectionCauseScopeDeniedPayload;
}

export interface BridgeRejectionCauseMaterializeBuildRejectedPayload {
  cause: MemberBuildRejection;
}

export interface BridgeRejectionCauseMaterializeBuildRejected {
  materialize_build_rejected: BridgeRejectionCauseMaterializeBuildRejectedPayload;
}

export interface BridgeRejectionCauseModelUnresolvablePayload {
  model: string;
}

export interface BridgeRejectionCauseModelUnresolvable {
  model_unresolvable: BridgeRejectionCauseModelUnresolvablePayload;
}

export interface BridgeRejectionCauseAuthBindingUnresolvablePayload {
  binding: string;
  realm: string;
}

export interface BridgeRejectionCauseAuthBindingUnresolvable {
  auth_binding_unresolvable: BridgeRejectionCauseAuthBindingUnresolvablePayload;
}

export interface BridgeRejectionCauseMcpCommandMissingPayload {
  server: string;
}

export interface BridgeRejectionCauseMcpCommandMissing {
  mcp_command_missing: BridgeRejectionCauseMcpCommandMissingPayload;
}

export interface BridgeRejectionCauseEnvKeyMissingPayload {
  key: string;
}

export interface BridgeRejectionCauseEnvKeyMissing {
  env_key_missing: BridgeRejectionCauseEnvKeyMissingPayload;
}

export interface BridgeRejectionCauseHostEngineVersionChangedPayload {
  bound: string;
  reported: string;
}

export interface BridgeRejectionCauseHostEngineVersionChanged {
  host_engine_version_changed: BridgeRejectionCauseHostEngineVersionChangedPayload;
}

export interface BridgeRejectionCauseModelNotRealtimePayload {
  model: string;
  provider: string;
}

export interface BridgeRejectionCauseModelNotRealtime {
  model_not_realtime: BridgeRejectionCauseModelNotRealtimePayload;
}

export interface BridgeRejectionCauseLiveAdapterUnavailablePayload {
  provider: string;
}

export interface BridgeRejectionCauseLiveAdapterUnavailable {
  live_adapter_unavailable: BridgeRejectionCauseLiveAdapterUnavailablePayload;
}

export interface BridgeRejectionCauseLiveTransportUnsupportedPayload {
  requested: string;
}

export interface BridgeRejectionCauseLiveTransportUnsupported {
  live_transport_unsupported: BridgeRejectionCauseLiveTransportUnsupportedPayload;
}

export interface BridgeRejectionCauseCapabilityMissingPayload {
  capability: string;
}

export interface BridgeRejectionCauseCapabilityMissing {
  capability_missing: BridgeRejectionCauseCapabilityMissingPayload;
}

export interface BridgeRejectionCauseSessionOwnershipConflictPayload {
  session_id: string;
}

export interface BridgeRejectionCauseSessionOwnershipConflict {
  session_ownership_conflict: BridgeRejectionCauseSessionOwnershipConflictPayload;
}

export interface BridgeRejectionCauseForkInstructionRefusedPayload {
  refusal: ForkInstructionRefusal;
}

export interface BridgeRejectionCauseForkInstructionRefused {
  fork_instruction_refused: BridgeRejectionCauseForkInstructionRefusedPayload;
}

export interface BridgeRejectionCauseInstructionTargetRefusedPayload {
  code: "invalid_request" | "digest_mismatch" | "stale_revision" | "revision_conflict" | "unknown_slot" | "slot_limit_exceeded" | "body_too_large" | "active_set_budget_exceeded" | "owned_by_mob" | "owned_by_session" | "owned_by_other_mob" | "slot_managed_by_activation" | "durability_unavailable" | "mob_terminal" | "malformed_instruction_history" | "prepared_authorization_required";
}

export interface BridgeRejectionCauseInstructionTargetRefused {
  instruction_target_refused: BridgeRejectionCauseInstructionTargetRefusedPayload;
}

export type BridgeRejectionCause = "forked_participant_not_found" | "forked_participant_tampered" | "forked_participant_expired" | "forked_participant_revoked" | "forked_participant_exhausted" | "forked_participant_busy" | "forked_participant_source_mismatch" | "forked_participant_route_mismatch" | "not_bound" | "stale_supervisor" | "sender_mismatch" | "already_bound" | "invalid_bootstrap_token" | "unsupported_protocol_version" | "forked_participant_protocol_unsupported" | "forked_participant_cleanup_debt" | "invalid_supervisor_spec" | "invalid_peer_spec" | "address_mismatch" | "unsupported" | "internal" | "bind_admission_outcome_unknown" | "stale_fence" | BridgeRejectionCauseStaleCursor | BridgeRejectionCauseOversizedEvent | BridgeRejectionCauseHistoryRowTooLarge | "unavailable" | BridgeRejectionCauseRuntimeRetirementInProgress | BridgeRejectionCauseScopeDenied | "spec_digest_mismatch" | BridgeRejectionCauseMaterializeBuildRejected | BridgeRejectionCauseModelUnresolvable | BridgeRejectionCauseAuthBindingUnresolvable | BridgeRejectionCauseMcpCommandMissing | "realm_backend_unavailable" | BridgeRejectionCauseEnvKeyMissing | BridgeRejectionCauseHostEngineVersionChanged | BridgeRejectionCauseModelNotRealtime | BridgeRejectionCauseLiveAdapterUnavailable | "live_transport_unavailable" | "live_channel_already_bound" | "live_channel_not_found" | BridgeRejectionCauseLiveTransportUnsupported | "resume_session_not_found" | BridgeRejectionCauseCapabilityMissing | "launch_mode_unsupported" | "launch_mode_placement_mismatch" | BridgeRejectionCauseSessionOwnershipConflict | BridgeRejectionCauseForkInstructionRefused | BridgeRejectionCauseInstructionTargetRefused;

export interface BridgeReplyBindMember {
  address: string;
  capabilities: BridgeCapabilities;
  member_fence: Record<string, unknown>;
  peer_id: string;
  result: "bind_member";
}

export interface BridgeReplyAck {
  ok: boolean;
  result: "ack";
}

export interface BridgeReplyObservation {
  accepting_inputs?: boolean | null;
  current_run_id?: string | null;
  last_error?: string | null;
  observed_at: string;
  peer_connectivity?: BridgePeerConnectivity | null;
  result: "observation";
  state: BridgeMemberRuntimeState;
}

export interface BridgeReplyDelivery {
  canonical_input_id?: string | null;
  input_id: string;
  outcome: BridgeDeliveryOutcome;
  result: "delivery";
}

export interface BridgeReplyTrackedInputCancelled {
  expected_member: BridgeMemberIncarnation;
  input_id: string;
  outcome: BridgeTrackedInputCancelOutcome;
  result: "tracked_input_cancelled";
}

export interface BridgeReplyMemberRunStopped {
  expected_member: BridgeMemberIncarnation;
  operation_id: OperationId;
  receipt: WireRunStopReceipt;
  result: "member_run_stopped";
}

export interface BridgeReplyRunStartsHeld {
  result: "run_starts_held";
  run: { run: "no_run" } | Record<string, unknown>;
}

export interface BridgeReplyRetire {
  outcome: Record<string, unknown>;
  result: "retire";
}

export interface BridgeReplyDestroy {
  inputs_abandoned: number;
  result: "destroy";
}

export interface BridgeReplySupervisorRotationFound {
  result: "supervisor_rotation";
  outcome: "found";
  state: Record<string, unknown>;
}

export interface BridgeReplySupervisorRotationNotFound {
  result: "supervisor_rotation";
  operation_id: string;
  outcome: "not_found";
}

export interface BridgeReplyRejected {
  cause: BridgeRejectionCause;
  reason: string;
  result: "rejected";
}

export interface BridgeReplyBindHost {
  address: string;
  binding_generation: number;
  capabilities: BridgeCapabilities;
  host_peer_id: string;
  live_endpoint?: string | null;
  result: "bind_host";
}

export interface BridgeReplyHostRebound {
  binding_generation: number;
  capabilities: BridgeCapabilities;
  host_peer_id: string;
  live_endpoint?: string | null;
  result: "host_rebound";
}

export interface BridgeReplyHostRevoked {
  binding_generation: number;
  epoch: number;
  host_peer_id: string;
  mob_id: string;
  released_members: string[];
  result: "host_revoked";
}

export interface BridgeReplyMemberHistoryPage {
  generation: number;
  page: WireMemberHistoryPageBody;
  result: "member_history_page";
}

export interface BridgeReplyMemberEventsPage {
  events: Record<string, unknown>[];
  fence_token: number;
  from_seq: number;
  generation: number;
  next_seq: number;
  outcomes_complete: boolean;
  result: "member_events_page";
  runtime_incarnation: string;
  turn_outcomes?: BridgeTurnOutcomeRecord[];
  watermark: number;
}

export interface BridgeReplyMemberMaterialized {
  adopted_first_turn?: "owed" | "started" | null;
  advertised_address: string;
  engine_version: string;
  launch_outcome: "fresh" | "resumed_live" | "resumed_from_snapshot";
  member_peer_id: string;
  member_pubkey: string;
  resolved_auth_binding?: WireAuthBindingRef | null;
  result: "member_materialized";
  session_id: string;
  spec_digest: string;
}

export interface BridgeReplyMemberReleased {
  disposal: Record<string, unknown>;
  result: "member_released";
}

export interface BridgeReplyHostStatus {
  capabilities: BridgeCapabilities;
  members: Record<string, unknown>[];
  result: "host_status";
  runtime_incarnation: string;
}

export interface BridgeReplyHostBindingDescriptorIssued {
  delegated_bootstrap_proof: string;
  descriptor: WireHostBindingDescriptor;
  result: "host_binding_descriptor_issued";
  target_supervisor: BridgePeerSpec;
}

export interface BridgeReplyMemberLiveChannelOpened {
  open: Record<string, unknown>;
  result: "member_live_channel_opened";
}

export interface BridgeReplyMemberLiveChannelClosed {
  result: "member_live_channel_closed";
  status: "closed";
}

export interface BridgeReplyMemberLiveChannelStatusReport {
  channel_id: string;
  result: "member_live_channel_status_report";
  status: WireLiveAdapterStatus;
}

export interface BridgeReplyMemberLiveChannelControlled {
  outcome: BridgeLiveControlOutcome;
  result: "member_live_channel_controlled";
}

export interface BridgeReplyMemberOperatorReply {
  outcome: Record<string, unknown>;
  request_id: string;
  result: "member_operator_reply";
}

export interface BridgeReplyForkedParticipantCreated {
  capability: Record<string, unknown>;
  result: "forked_participant_created";
}

export interface BridgeReplyForkedParticipantRevoked {
  outcome: Record<string, unknown> | { outcome: "pending_attached_release" } | { outcome: "converged" };
  result: "forked_participant_revoked";
}

export interface BridgeReplyHostFeatures {
  features?: string[];
  result: "host_features";
}

export interface BridgeReplyMemberVisibleTools {
  names?: string[] | null;
  result: "member_visible_tools";
}

export interface BridgeReplyMemberInstructionTargetRecorded {
  disposition: "recorded" | "already_recorded";
  result: "member_instruction_target_recorded";
  target_generation: number;
}

export interface BridgeReplyMemberInstructionTargetReleased {
  disposition?: "released" | "already_unowned" | null;
  result: "member_instruction_target_released";
}

export interface BridgeReplyMemberQuiesced {
  agent_identity: string;
  generation: number;
  outcome: Record<string, unknown>;
  result: "member_quiesced";
}

export type BridgeReply = BridgeReplyBindMember | BridgeReplyAck | BridgeReplyObservation | BridgeReplyDelivery | BridgeReplyTrackedInputCancelled | BridgeReplyMemberRunStopped | BridgeReplyRunStartsHeld | BridgeReplyRetire | BridgeReplyDestroy | BridgeReplySupervisorRotationFound | BridgeReplySupervisorRotationNotFound | BridgeReplyRejected | BridgeReplyBindHost | BridgeReplyHostRebound | BridgeReplyHostRevoked | BridgeReplyMemberHistoryPage | BridgeReplyMemberEventsPage | BridgeReplyMemberMaterialized | BridgeReplyMemberReleased | BridgeReplyHostStatus | BridgeReplyHostBindingDescriptorIssued | BridgeReplyMemberLiveChannelOpened | BridgeReplyMemberLiveChannelClosed | BridgeReplyMemberLiveChannelStatusReport | BridgeReplyMemberLiveChannelControlled | BridgeReplyMemberOperatorReply | BridgeReplyForkedParticipantCreated | BridgeReplyForkedParticipantRevoked | BridgeReplyHostFeatures | BridgeReplyMemberVisibleTools | BridgeReplyMemberInstructionTargetRecorded | BridgeReplyMemberInstructionTargetReleased | BridgeReplyMemberQuiesced;

export interface ContentBlockText {
  text: string;
  type: "text";
}

export interface ContentBlockImageInline {
  media_type: string;
  type: "image";
  data: string;
  source: "inline";
}

export interface ContentBlockImageBlob {
  media_type: string;
  type: "image";
  blob_id: BlobId;
  source: "blob";
}

export interface ContentBlockVideoInline {
  duration_ms: number;
  media_type: string;
  type: "video";
  data: string;
  source: "inline";
}

export interface ContentBlockVideoUri {
  duration_ms: number;
  media_type: string;
  type: "video";
  source: "uri";
  uri: string;
}

export interface ContentBlockStructured {
  data: unknown;
  type: "structured";
}

export interface ContentBlockSkillContext {
  skill_key: SkillKey;
  text: string;
  type: "skill_context";
}

export type ContentBlock = ContentBlockText | ContentBlockImageInline | ContentBlockImageBlob | ContentBlockVideoInline | ContentBlockVideoUri | ContentBlockStructured | ContentBlockSkillContext;

export type ContentInput = string | ContentBlock[];

export interface CommsSendParamsInput {
  allow_self_session?: boolean | null;
  blocks?: ContentBlock[] | null;
  body: string;
  handling_mode?: HandlingMode | null;
  kind: "input";
  session_id: string;
  source?: "tcp" | "uds" | "stdin" | "webhook" | "rpc" | null;
  stream?: "none" | "reserve_interaction" | null;
}

export interface CommsSendParamsPeerMessage {
  blocks?: ContentBlock[] | null;
  body: string;
  content_taint?: SendTaintOverride | null;
  handling_mode?: HandlingMode | null;
  kind: "peer_message";
  session_id: string;
  to: PeerId;
}

export interface CommsSendParamsPeerLifecycle {
  kind: "peer_lifecycle";
  lifecycle_kind: "mob.peer_added" | "mob.peer_retired" | "mob.peer_unwired" | "mob.dismiss" | "mob.kickoff_pending" | "mob.kickoff_starting" | "mob.kickoff_started" | "mob.kickoff_callback_pending" | "mob.kickoff_failed" | "mob.kickoff_cancelled";
  params: CommsPeerLifecycleParams;
  session_id: string;
  to: PeerId;
}

export interface CommsSendParamsPeerRequest {
  blocks?: ContentBlock[] | null;
  content_taint?: SendTaintOverride | null;
  handling_mode?: HandlingMode | null;
  intent: CommsPeerRequestIntent;
  kind: "peer_request";
  params: CommsPeerRequestParams;
  session_id: string;
  stream?: "none" | "reserve_interaction" | null;
  to: PeerId;
}

export interface CommsSendParamsPeerResponse {
  blocks?: ContentBlock[] | null;
  content_taint?: SendTaintOverride | null;
  handling_mode?: HandlingMode | null;
  in_reply_to: InteractionId;
  kind: "peer_response";
  result?: CommsPeerResponseResult | null;
  session_id: string;
  status: "accepted" | "completed" | "failed";
  to: PeerId;
}

export type CommsSendParams = CommsSendParamsInput | CommsSendParamsPeerMessage | CommsSendParamsPeerLifecycle | CommsSendParamsPeerRequest | CommsSendParamsPeerResponse;

export type PeerIngressTerminalOutcomeKind = "accepted" | "deduplicated" | "rejected";

export interface PeerDeliveryOutcomeDurablyResolvedPayload {
  outcome: PeerIngressTerminalOutcomeKind;
}

export interface PeerDeliveryOutcomeDurablyResolved {
  durably_resolved: PeerDeliveryOutcomeDurablyResolvedPayload;
}

export type PeerDeliveryOutcome = PeerDeliveryOutcomeDurablyResolved | "acked" | "volatile_handed_off" | "queued";

export interface CommsSendResultInputAccepted {
  interaction_id: string;
  kind: "input_accepted";
  stream_reserved: boolean;
}

export interface CommsSendResultPeerMessageSent {
  delivery: PeerDeliveryOutcome;
  envelope_id: string;
  kind: "peer_message_sent";
}

export interface CommsSendResultPeerLifecycleSent {
  delivery: PeerDeliveryOutcome;
  envelope_id: string;
  kind: "peer_lifecycle_sent";
}

export interface CommsSendResultPeerRequestSent {
  delivery: PeerDeliveryOutcome;
  envelope_id: string;
  interaction_id: string;
  kind: "peer_request_sent";
  request_id: string;
  stream_reserved: boolean;
}

export interface CommsSendResultPeerResponseSent {
  delivery: PeerDeliveryOutcome;
  envelope_id: string;
  in_reply_to: string;
  kind: "peer_response_sent";
}

export type CommsSendResult = CommsSendResultInputAccepted | CommsSendResultPeerMessageSent | CommsSendResultPeerLifecycleSent | CommsSendResultPeerRequestSent | CommsSendResultPeerResponseSent;

export type CommsPeerUnreachableReason = "offline_or_no_ack" | "transport_error";

export type AdmissionDropReason = "untrusted_sender" | "classification_rejected" | "session_closed" | "inbox_full";

export type CommsSendRequiredAction = "reconcile";

export type DurableResumeHold = "tail_held_for_recovery" | "recovery_refused" | "evidence_quarantined" | "audited_endpoint_divergence";

export interface PeerWakeRefusalMemberBroken {
  hold?: DurableResumeHold | null;
  kind: "member_broken";
  reason: string;
}

export interface PeerWakeRefusalMemberRetiring {
  kind: "member_retiring";
}

export interface PeerWakeRefusalMobNotRunning {
  kind: "mob_not_running";
}

export interface PeerWakeRefusalAdmissionClosed {
  kind: "admission_closed";
}

export interface PeerWakeRefusalWakeTimedOut {
  kind: "wake_timed_out";
}

export interface PeerWakeRefusalMobUnavailable {
  kind: "mob_unavailable";
}

export interface PeerWakeRefusalMaterializationLost {
  kind: "materialization_lost";
}

export interface PeerWakeRefusalNonAuthoritativeComposition {
  kind: "non_authoritative_composition";
}

export interface PeerWakeRefusalHostPreparationPending {
  kind: "host_preparation_pending";
}

export interface PeerWakeRefusalResumeGateUnavailable {
  kind: "resume_gate_unavailable";
}

export interface PeerWakeRefusalHostOwned {
  kind: "host_owned";
}

export interface PeerWakeRefusalLifecycleOriginFenced {
  kind: "lifecycle_origin_fenced";
}

export interface PeerWakeRefusalSenderWaking {
  kind: "sender_waking";
}

export type PeerWakeRefusal = PeerWakeRefusalMemberBroken | PeerWakeRefusalMemberRetiring | PeerWakeRefusalMobNotRunning | PeerWakeRefusalAdmissionClosed | PeerWakeRefusalWakeTimedOut | PeerWakeRefusalMobUnavailable | PeerWakeRefusalMaterializationLost | PeerWakeRefusalNonAuthoritativeComposition | PeerWakeRefusalHostPreparationPending | PeerWakeRefusalResumeGateUnavailable | PeerWakeRefusalHostOwned | PeerWakeRefusalLifecycleOriginFenced | PeerWakeRefusalSenderWaking;

export interface CommsSendErrorDataPeerNotFoundOrNotTrusted {
  code: "peer_not_found_or_not_trusted";
  message: string;
  peer: string;
}

export interface CommsSendErrorDataPeerUnreachable {
  code: "peer_unreachable";
  details?: string | null;
  message: string;
  peer: string;
  reason: CommsPeerUnreachableReason;
}

export interface CommsSendErrorDataPeerAdmissionDropped {
  code: "peer_admission_dropped";
  message: string;
  peer: string;
  reason: AdmissionDropReason;
}

export interface CommsSendErrorDataPeerInputRejected {
  code: "peer_input_rejected";
  envelope_id: string;
  message: string;
  peer: string;
}

export interface CommsSendErrorDataSendAmbiguous {
  code: "send_ambiguous";
  envelope_id: string;
  message: string;
  required_action: CommsSendRequiredAction;
  retry_safe: boolean;
}

export interface CommsSendErrorDataSendFailed {
  code: "send_failed";
  message: string;
}

export interface CommsSendErrorDataInvalidCommand {
  code: "invalid_command";
  message: string;
}

export interface CommsSendErrorDataPeerWakeRefused {
  code: "peer_wake_refused";
  envelope_id: string;
  message: string;
  peer: string;
  refusal: PeerWakeRefusal;
  retryable: boolean;
}

export type CommsSendErrorData = CommsSendErrorDataPeerNotFoundOrNotTrusted | CommsSendErrorDataPeerUnreachable | CommsSendErrorDataPeerAdmissionDropped | CommsSendErrorDataPeerInputRejected | CommsSendErrorDataSendAmbiguous | CommsSendErrorDataSendFailed | CommsSendErrorDataInvalidCommand | CommsSendErrorDataPeerWakeRefused;

export type CommsChecksumTokenResultIntent = "checksum_token";

export type CommsPeerRequestIntent = "supervisor.bridge" | "checksum_token";

export type CommsPeerRequestParams = BridgeCommand | CommsChecksumTokenParams;

export type CommsPeerResponseResult = BridgeReply | CommsChecksumTokenResult;

export type HandlingMode = "queue" | "steer";

export type PeerId = string;

export type PeerName = string;

export type PeerTransport = "inproc" | "uds" | "tcp";

export type PeerDirectorySource = "trusted" | "inproc" | "trusted_and_inproc" | "unknown";

export type PeerSendability = "peer_message" | "peer_request" | "peer_response";

export type SenderContentTaint = "clean" | "tainted";

export type SendTaintOverride = { declare: SenderContentTaint } | "undeclared";

export interface WireRenderMetadata {
  class: WireRenderClass;
  salience?: WireRenderSalience | null;
}

export interface WireTrustedPeerIdentityEd25519PublicKey {
  kind: "ed25519_public_key";
  public_key: string;
}

export type WireTrustedPeerIdentity = WireTrustedPeerIdentityEd25519PublicKey;

export interface WireTrustedPeerSpec {
  address: string;
  identity: WireTrustedPeerIdentity;
  name: string;
}

export interface RuntimeStateResult {
  state: WireRuntimeState;
}

export interface RealtimeAudioFormat {
  channels: number;
  mime_type: string;
  sample_rate_hz: number;
}

export interface RealtimeCapabilities {
  audio_input_format?: RealtimeAudioFormat | null;
  audio_output_format?: RealtimeAudioFormat | null;
  input_kinds?: RealtimeInputKind[];
  interrupt_supported: boolean;
  output_kinds?: RealtimeOutputKind[];
  tool_lifecycle_events_supported: boolean;
  transcript_supported: boolean;
  turning_modes?: RealtimeTurningMode[];
  video_supported: boolean;
}

export interface RealtimeTextChunk {
  text: string;
}

export interface RealtimeAudioChunk {
  channels: number;
  data: string;
  mime_type: string;
  sample_rate_hz: number;
}

export interface RealtimeVideoChunk {
  data: string;
  mime_type: string;
}

export interface RealtimeImageChunk {
  data: string;
  idempotency_key: string;
  mime_type: string;
}

export interface LiveOpenParams {
  execution_identity?: Record<string, unknown> | null;
  seed_max_chars?: number | null;
  session_id: string;
  transport?: LiveOpenTransport | null;
  turning_mode?: RealtimeTurningMode | null;
}

export interface WireLiveChannelCapabilities {
  audio_in: boolean;
  audio_out: boolean;
  barge_in_supported: boolean;
  image_in: boolean;
  provider_native_resume: boolean;
  text_in: boolean;
  text_out: boolean;
  transcript_supported: boolean;
  video_in: boolean;
}

export interface WireLiveContinuityModeFresh {
  mode: "fresh";
}

export interface WireLiveContinuityModeTranscriptOnly {
  mode: "transcript_only";
}

export interface WireLiveContinuityModeDegraded {
  mode: "degraded";
}

export interface WireLiveContinuityModeProviderNativeResume {
  mode: "provider_native_resume";
  provider_session_id: string;
}

export interface WireLiveContinuityModeUnknown {
  debug: string;
  mode: "unknown";
}

export type WireLiveContinuityMode = WireLiveContinuityModeFresh | WireLiveContinuityModeTranscriptOnly | WireLiveContinuityModeDegraded | WireLiveContinuityModeProviderNativeResume | WireLiveContinuityModeUnknown;

export interface WireLiveTransportBootstrapWebsocket {
  token: string;
  transport: "websocket";
  url: string;
}

export interface WireLiveTransportBootstrapWebrtc {
  answer_method: string;
  http_url?: string | null;
  token: string;
  transport: "webrtc";
}

export interface WireLiveTransportBootstrapUnknown {
  debug: string;
  transport: "unknown";
}

export type WireLiveTransportBootstrap = WireLiveTransportBootstrapWebsocket | WireLiveTransportBootstrapWebrtc | WireLiveTransportBootstrapUnknown;

export type WireLiveOpenAdvisory = "staged_prompt_refused" | string;

export interface LiveOpenResult {
  advisories?: WireLiveOpenAdvisory[];
  capabilities: WireLiveChannelCapabilities;
  channel_id: string;
  continuity: WireLiveContinuityMode;
  transport: WireLiveTransportBootstrap;
}

export interface LiveWebrtcAnswerParams {
  channel_id: string;
  offer_sdp: string;
  token: string;
}

export interface LiveWebrtcAnswerResult {
  answer_sdp: string;
}

export interface LiveChannelParams {
  channel_id: string;
}

export interface WireLiveProviderInputLatencyReading {
  backlog_ms: number;
  measured_at_reflected_clock_ms: number;
}

export interface WireLiveProviderInputLatency {
  latest?: WireLiveProviderInputLatencyReading | null;
  reflected_input_clock_ms: number;
}

export interface LiveStatusResult {
  channel_id: string;
  provider_input_latency?: WireLiveProviderInputLatency | null;
  status: WireLiveAdapterStatus;
}

export interface LiveAssistantOutputAvailableParams {
  channel_id: string;
  content_index: number;
  output_id: string;
}

export interface LiveMediaHealthRequestedParams {
  channel_id: string;
  output_id: string;
}

export type LiveAssistantPlaybackHint = "duck" | "restore";

export interface LiveAssistantPlaybackHintParams {
  channel_id: string;
  hint: LiveAssistantPlaybackHint;
}

export interface LiveMediaHealthParams {
  audible_frames: number;
  channel_id: string;
  decoded_frames: number;
  max_rms: number;
  output_id: string;
}

export type LiveMediaHealthVerdict = "audible" | "media_fault";

export interface LiveMediaHealthResult {
  reopen_recommended?: boolean;
  verdict: LiveMediaHealthVerdict;
}

export interface LiveSendInputParams {
  channel_id: string;
  chunk: LiveInputChunkWire;
}

export interface LiveSendInputErrorData {
  error_code: WireLiveAdapterErrorCode;
}

export interface LiveTruncateParams {
  audio_played_ms: number;
  channel_id: string;
  content_index?: number | null;
  item_id?: string | null;
  output_id?: string | null;
  reported_playback_prefix?: string | null;
}

export interface LivePlaybackCompleteParams {
  channel_id: string;
  output_id: string;
}

export interface WireLiveResponseModalityAudio {
  modality: "audio";
}

export interface WireLiveResponseModalityText {
  modality: "text";
}

export interface WireLiveResponseModalityUnknown {
  debug: string;
  modality: "unknown";
}

export type WireLiveResponseModality = WireLiveResponseModalityAudio | WireLiveResponseModalityText | WireLiveResponseModalityUnknown;

export interface LiveCommitInputParams {
  channel_id: string;
  response_modality?: WireLiveResponseModality | null;
}

export type LiveRefreshStatus = "queued";

export interface LiveRefreshResult {
  status: LiveRefreshStatus;
}

export type LiveCloseStatus = "closed";

export interface LiveCloseResult {
  status: LiveCloseStatus;
}

export type LiveSendInputStatus = "sent";

export interface LiveSendInputResult {
  status: LiveSendInputStatus;
}

export type LiveCommitInputStatus = "committed";

export interface LiveCommitInputResult {
  status: LiveCommitInputStatus;
}

export type LiveInterruptStatus = "interrupted";

export interface LiveInterruptResult {
  status: LiveInterruptStatus;
}

export type LiveTruncateStatus = "truncated";

export interface LiveTruncateResult {
  status: LiveTruncateStatus;
}

export type LivePlaybackCompleteStatus = "completed";

export interface LivePlaybackCompleteResult {
  status: LivePlaybackCompleteStatus;
}

export interface LiveInputChunkWireAudio {
  channels: number;
  data: string;
  kind: "audio";
  sample_rate_hz: number;
}

export interface LiveInputChunkWireText {
  kind: "text";
  text: string;
}

export interface LiveInputChunkWireImage {
  data: string;
  idempotency_key: string;
  kind: "image";
  mime: string;
}

export interface LiveInputChunkWireVideoFrame {
  codec: string;
  data: string;
  kind: "video_frame";
  timestamp_ms: number;
}

export type LiveInputChunkWire = LiveInputChunkWireAudio | LiveInputChunkWireText | LiveInputChunkWireImage | LiveInputChunkWireVideoFrame;

export interface RealtimeTranscriptEventItemObserved {
  item_id: string;
  previous_item_id?: string | null;
  response_id?: string | null;
  role: RealtimeTranscriptRole;
  type: "item_observed";
}

export interface RealtimeTranscriptEventItemSkipped {
  item_id: string;
  previous_item_id?: string | null;
  type: "item_skipped";
}

export interface RealtimeTranscriptEventUserTranscriptFinal {
  content_index: number;
  item_id: string;
  previous_item_id?: string | null;
  text: string;
  type: "user_transcript_final";
}

export interface RealtimeTranscriptEventAssistantTextDelta {
  content_index: number;
  delta: string;
  delta_id: string;
  item_id: string;
  previous_item_id?: string | null;
  response_id: string;
  type: "assistant_text_delta";
}

export interface RealtimeTranscriptEventAssistantTranscriptDelta {
  content_index: number;
  delta: string;
  delta_id: string;
  item_id: string;
  previous_item_id?: string | null;
  response_id: string;
  type: "assistant_transcript_delta";
}

export interface RealtimeTranscriptEventAssistantTranscriptTruncated {
  content_index: number;
  item_id: string;
  response_id: string;
  text: string;
  type: "assistant_transcript_truncated";
}

export interface RealtimeTranscriptEventAssistantTranscriptFinalText {
  content_index: number;
  item_id: string;
  response_id: string;
  text: string;
  type: "assistant_transcript_final_text";
}

export interface RealtimeTranscriptEventAssistantTurnCompleted {
  response_id: string;
  stop_reason: "end_turn" | "tool_use" | "max_tokens" | "stop_sequence" | "content_filter" | "cancelled" | "refusal" | "pause_turn" | "context_window_exceeded";
  type: "assistant_turn_completed";
  usage: Record<string, unknown>;
}

export interface RealtimeTranscriptEventAssistantTurnInterrupted {
  response_id: string;
  type: "assistant_turn_interrupted";
}

export interface RealtimeTranscriptEventAssistantTurnFailed {
  response_id: string;
  type: "assistant_turn_failed";
}

export type RealtimeTranscriptEvent = RealtimeTranscriptEventItemObserved | RealtimeTranscriptEventItemSkipped | RealtimeTranscriptEventUserTranscriptFinal | RealtimeTranscriptEventAssistantTextDelta | RealtimeTranscriptEventAssistantTranscriptDelta | RealtimeTranscriptEventAssistantTranscriptTruncated | RealtimeTranscriptEventAssistantTranscriptFinalText | RealtimeTranscriptEventAssistantTurnCompleted | RealtimeTranscriptEventAssistantTurnInterrupted | RealtimeTranscriptEventAssistantTurnFailed;

export type RealtimeTranscriptRole = "user" | "assistant";

export interface WireLiveDegradationReasonRateLimited {
  kind: "rate_limited";
}

export interface WireLiveDegradationReasonProviderThrottled {
  kind: "provider_throttled";
}

export interface WireLiveDegradationReasonNetworkUnstable {
  kind: "network_unstable";
}

export interface WireLiveDegradationReasonOther {
  detail: string;
  kind: "other";
}

export interface WireLiveDegradationReasonUnknown {
  debug: string;
  kind: "unknown";
}

export type WireLiveDegradationReason = WireLiveDegradationReasonRateLimited | WireLiveDegradationReasonProviderThrottled | WireLiveDegradationReasonNetworkUnstable | WireLiveDegradationReasonOther | WireLiveDegradationReasonUnknown;

export type WireLiveCloseReason = "media_fault";

export interface WireLiveAdapterStatusIdle {
  status: "idle";
}

export interface WireLiveAdapterStatusOpening {
  status: "opening";
}

export interface WireLiveAdapterStatusReady {
  status: "ready";
}

export interface WireLiveAdapterStatusDegraded {
  reason: WireLiveDegradationReason;
  status: "degraded";
}

export interface WireLiveAdapterStatusClosing {
  status: "closing";
}

export interface WireLiveAdapterStatusClosed {
  reason?: WireLiveCloseReason | null;
  reopen_recommended?: boolean;
  status: "closed";
}

export interface WireLiveAdapterStatusUnknown {
  debug: string;
  status: "unknown";
}

export type WireLiveAdapterStatus = WireLiveAdapterStatusIdle | WireLiveAdapterStatusOpening | WireLiveAdapterStatusReady | WireLiveAdapterStatusDegraded | WireLiveAdapterStatusClosing | WireLiveAdapterStatusClosed | WireLiveAdapterStatusUnknown;

export interface WireLiveConfigRejectionReasonChannelIdentitySwap {
  auth_binding_changed?: boolean;
  from_model: string;
  from_provider: WireProvider;
  kind: "channel_identity_swap";
  to_model: string;
  to_provider: WireProvider;
}

export interface WireLiveConfigRejectionReasonNonRealtimeResolution {
  detail: string;
  kind: "non_realtime_resolution";
}

export interface WireLiveConfigRejectionReasonImageInputNotImplemented {
  kind: "image_input_not_implemented";
}

export interface WireLiveConfigRejectionReasonImageInputUnsupportedMime {
  kind: "image_input_unsupported_mime";
  mime_type: string;
}

export interface WireLiveConfigRejectionReasonImageInputContentMismatch {
  kind: "image_input_content_mismatch";
  mime_type: string;
}

export interface WireLiveConfigRejectionReasonImageInputInvalidBase64 {
  kind: "image_input_invalid_base64";
}

export interface WireLiveConfigRejectionReasonImageInputTooLarge {
  actual_bytes: number;
  kind: "image_input_too_large";
  max_bytes: number;
}

export interface WireLiveConfigRejectionReasonImageInputIdempotencyKeyInvalid {
  actual_bytes: number;
  kind: "image_input_idempotency_key_invalid";
  max_bytes: number;
}

export interface WireLiveConfigRejectionReasonImageInputIdempotencyConflict {
  kind: "image_input_idempotency_conflict";
}

export interface WireLiveConfigRejectionReasonImageInputHistoryBudgetExceeded {
  kind: "image_input_history_budget_exceeded";
  max_decoded_bytes: number;
}

export interface WireLiveConfigRejectionReasonImageInputRequiresCommit {
  kind: "image_input_requires_commit";
}

export interface WireLiveConfigRejectionReasonInputTooLarge {
  actual_bytes: number;
  kind: "input_too_large";
  max_bytes: number;
}

export interface WireLiveConfigRejectionReasonInputBackpressured {
  kind: "input_backpressured";
  max_pending_bytes: number;
}

export interface WireLiveConfigRejectionReasonImageInputBackpressured {
  kind: "image_input_backpressured";
  max_pending_bytes: number;
}

export interface WireLiveConfigRejectionReasonImageInputTransportUnsupported {
  kind: "image_input_transport_unsupported";
  transport: string;
}

export interface WireLiveConfigRejectionReasonVideoFrameInputNotImplemented {
  kind: "video_frame_input_not_implemented";
}

export interface WireLiveConfigRejectionReasonUnsupportedInputChunkVariant {
  kind: "unsupported_input_chunk_variant";
}

export interface WireLiveConfigRejectionReasonRefreshModelSwap {
  from_model: string;
  kind: "refresh_model_swap";
  to_model: string;
}

export interface WireLiveConfigRejectionReasonRefreshProviderSwap {
  from_provider: WireProvider;
  kind: "refresh_provider_swap";
  to_provider: WireProvider;
}

export interface WireLiveConfigRejectionReasonRefreshAudioConfigMismatch {
  detail: string;
  kind: "refresh_audio_config_mismatch";
}

export interface WireLiveConfigRejectionReasonRefreshTranscriptRewriteRequiresReopen {
  kind: "refresh_transcript_rewrite_requires_reopen";
}

export interface WireLiveConfigRejectionReasonAudioInputFormatMismatch {
  actual_channels: number;
  actual_sample_rate_hz: number;
  expected_channels: number;
  expected_sample_rate_hz: number;
  kind: "audio_input_format_mismatch";
}

export interface WireLiveConfigRejectionReasonOther {
  detail: string;
  kind: "other";
}

export interface WireLiveConfigRejectionReasonUnknown {
  debug: string;
  kind: "unknown";
}

export type WireLiveConfigRejectionReason = WireLiveConfigRejectionReasonChannelIdentitySwap | WireLiveConfigRejectionReasonNonRealtimeResolution | WireLiveConfigRejectionReasonImageInputNotImplemented | WireLiveConfigRejectionReasonImageInputUnsupportedMime | WireLiveConfigRejectionReasonImageInputContentMismatch | WireLiveConfigRejectionReasonImageInputInvalidBase64 | WireLiveConfigRejectionReasonImageInputTooLarge | WireLiveConfigRejectionReasonImageInputIdempotencyKeyInvalid | WireLiveConfigRejectionReasonImageInputIdempotencyConflict | WireLiveConfigRejectionReasonImageInputHistoryBudgetExceeded | WireLiveConfigRejectionReasonImageInputRequiresCommit | WireLiveConfigRejectionReasonInputTooLarge | WireLiveConfigRejectionReasonInputBackpressured | WireLiveConfigRejectionReasonImageInputBackpressured | WireLiveConfigRejectionReasonImageInputTransportUnsupported | WireLiveConfigRejectionReasonVideoFrameInputNotImplemented | WireLiveConfigRejectionReasonUnsupportedInputChunkVariant | WireLiveConfigRejectionReasonRefreshModelSwap | WireLiveConfigRejectionReasonRefreshProviderSwap | WireLiveConfigRejectionReasonRefreshAudioConfigMismatch | WireLiveConfigRejectionReasonRefreshTranscriptRewriteRequiresReopen | WireLiveConfigRejectionReasonAudioInputFormatMismatch | WireLiveConfigRejectionReasonOther | WireLiveConfigRejectionReasonUnknown;

export interface WireLiveAdapterErrorCodeConnectionFailed {
  code: "connection_failed";
}

export interface WireLiveAdapterErrorCodeConnectionLost {
  code: "connection_lost";
}

export interface WireLiveAdapterErrorCodeConfigRejected {
  code: "config_rejected";
  reason: WireLiveConfigRejectionReason;
}

export interface WireLiveAdapterErrorCodeProviderError {
  code: "provider_error";
}

export interface WireLiveAdapterErrorCodeAuthenticationFailed {
  code: "authentication_failed";
}

export interface WireLiveAdapterErrorCodeInternalError {
  code: "internal_error";
}

export interface WireLiveAdapterErrorCodeOther {
  code: "other";
  raw: string;
}

export interface WireLiveAdapterErrorCodeUnknown {
  code: "unknown";
  debug: string;
}

export type WireLiveAdapterErrorCode = WireLiveAdapterErrorCodeConnectionFailed | WireLiveAdapterErrorCodeConnectionLost | WireLiveAdapterErrorCodeConfigRejected | WireLiveAdapterErrorCodeProviderError | WireLiveAdapterErrorCodeAuthenticationFailed | WireLiveAdapterErrorCodeInternalError | WireLiveAdapterErrorCodeOther | WireLiveAdapterErrorCodeUnknown;

export interface WireLiveResponseFailureStatusUnknownPayload {
  debug: string;
}

export interface WireLiveResponseFailureStatusUnknown {
  unknown: WireLiveResponseFailureStatusUnknownPayload;
}

export type WireLiveResponseFailureStatus = "failed" | "incomplete" | "in_progress" | WireLiveResponseFailureStatusUnknown;

export interface WireLiveResponseFailure {
  code?: string | null;
  message?: string | null;
  reason?: string | null;
  status: WireLiveResponseFailureStatus;
}

export interface WireLiveAdapterObservationReady {
  observation: "ready";
}

export interface WireLiveAdapterObservationUserTranscriptFinal {
  content_index?: number | null;
  observation: "user_transcript_final";
  previous_item_id?: string | null;
  provider_item_id?: string | null;
  text: string;
}

export interface WireLiveAdapterObservationAssistantTextDelta {
  content_index?: number | null;
  delta: string;
  delta_id?: string | null;
  observation: "assistant_text_delta";
  previous_item_id?: string | null;
  provider_item_id?: string | null;
  response_id?: string | null;
}

export interface WireLiveAdapterObservationAssistantTranscriptDelta {
  content_index?: number | null;
  delta: string;
  delta_id?: string | null;
  observation: "assistant_transcript_delta";
  previous_item_id?: string | null;
  provider_item_id?: string | null;
  response_id?: string | null;
}

export interface WireLiveAdapterObservationAssistantAudioChunk {
  channels: number;
  content_index?: number | null;
  data: string;
  item_id?: string | null;
  observation: "assistant_audio_chunk";
  response_id?: string | null;
  sample_rate_hz: number;
}

export interface WireLiveAdapterObservationAssistantTranscriptFinal {
  content_index?: number | null;
  observation: "assistant_transcript_final";
  previous_item_id?: string | null;
  provider_item_id: string;
  response_id?: string | null;
  stop_reason: WireStopReason;
  text: string;
  usage: WireUsage;
}

export interface WireLiveAdapterObservationAssistantTranscriptTruncated {
  content_index?: number | null;
  interaction_id?: string | null;
  observation: "assistant_transcript_truncated";
  previous_item_id?: string | null;
  provider_item_id?: string | null;
  response_id?: string | null;
  text?: string | null;
}

export interface WireLiveAdapterObservationRealtimeTranscript {
  event: RealtimeTranscriptEvent;
  observation: "realtime_transcript";
}

export interface WireLiveAdapterObservationUserContentCommitted {
  content_index: number;
  idempotency_key: string;
  item_id: string;
  media_type: string;
  observation: "user_content_committed";
  previous_item_id?: string | null;
}

export interface WireLiveAdapterObservationToolCallRequested {
  arguments: unknown;
  observation: "tool_call_requested";
  provider_call_id: string;
  tool_name: string;
}

export interface WireLiveAdapterObservationTurnInterrupted {
  observation: "turn_interrupted";
  response_id?: string | null;
}

export interface WireLiveAdapterObservationTurnCompleted {
  observation: "turn_completed";
  response_id?: string | null;
  stop_reason: WireStopReason;
  usage: Record<string, unknown>;
}

export interface WireLiveAdapterObservationStatusChanged {
  observation: "status_changed";
  status: WireLiveAdapterStatus;
}

export interface WireLiveAdapterObservationError {
  code: WireLiveAdapterErrorCode;
  message: string;
  observation: "error";
}

export interface WireLiveAdapterObservationCommandRejected {
  code: WireLiveAdapterErrorCode;
  message: string;
  observation: "command_rejected";
}

export interface WireLiveAdapterObservationUnknown {
  debug: string;
  observation: "unknown";
}

export interface WireLiveAdapterObservationTurnFailed {
  failure: WireLiveResponseFailure;
  observation: "turn_failed";
  response_id?: string | null;
  usage?: Record<string, unknown> | null;
}

export type WireLiveAdapterObservation = WireLiveAdapterObservationReady | WireLiveAdapterObservationUserTranscriptFinal | WireLiveAdapterObservationAssistantTextDelta | WireLiveAdapterObservationAssistantTranscriptDelta | WireLiveAdapterObservationAssistantAudioChunk | WireLiveAdapterObservationAssistantTranscriptFinal | WireLiveAdapterObservationAssistantTranscriptTruncated | WireLiveAdapterObservationRealtimeTranscript | WireLiveAdapterObservationUserContentCommitted | WireLiveAdapterObservationToolCallRequested | WireLiveAdapterObservationTurnInterrupted | WireLiveAdapterObservationTurnCompleted | WireLiveAdapterObservationStatusChanged | WireLiveAdapterObservationError | WireLiveAdapterObservationCommandRejected | WireLiveAdapterObservationUnknown | WireLiveAdapterObservationTurnFailed;

export interface RuntimeAcceptResult {
  existing_id?: string | null;
  input_id?: string | null;
  outcome_type: RuntimeAcceptOutcomeType;
  policy?: "stage" | "queue" | "immediate" | null;
  reason?: string | null;
  state?: Record<string, unknown> | null;
}

export interface WireInputStateHistoryEntry {
  from: WireInputLifecycleState;
  reason?: string | null;
  timestamp: string;
  to: WireInputLifecycleState;
}

export interface WireInputState {
  attempt_count?: number;
  created_at: string;
  current_state: WireInputLifecycleState;
  durability?: "durable" | "volatile" | "ephemeral" | null;
  history?: WireInputStateHistoryEntry[];
  idempotency_key?: string | null;
  input_id: string;
  last_boundary_sequence?: number | null;
  last_run_id?: string | null;
  persisted_input?: Record<string, unknown> | null;
  policy?: "stage" | "queue" | "immediate" | null;
  reconstruction_source?: "live" | "event_store" | "snapshot" | "replay" | null;
  recovery_count?: number;
  terminal_outcome?: WireInputTerminalOutcome | null;
  updated_at: string;
}

export interface ScheduleListResult {
  schedules: Schedule[];
}

export interface ScheduleOccurrencesResult {
  occurrences: Record<string, unknown>[];
}

export interface WireResolvedModelCapabilities {
  image_generation?: boolean;
  image_input?: boolean;
  image_tool_results?: boolean;
  inline_video?: boolean;
  mid_conversation_system_messages?: boolean;
  realtime?: boolean;
  vision?: boolean;
  web_search?: boolean;
}

export interface WireSessionInfo {
  created_at: number;
  is_active: boolean;
  labels?: Record<string, string>;
  last_assistant_text?: string | null;
  message_count: number;
  model: string;
  provider: string;
  resolved_capabilities?: WireResolvedModelCapabilities | null;
  session_id: string;
  session_ref?: string | null;
  updated_at: number;
}

export interface WireSessionSummary {
  created_at: number;
  is_active: boolean;
  labels?: Record<string, string>;
  message_count: number;
  session_id: string;
  session_ref?: string | null;
  total_tokens: number;
  updated_at: number;
}

export interface ContractVersion {
  major: number;
  minor: number;
  patch: number;
}

export interface CatalogModelEntry {
  context_window?: number | null;
  display_name: string;
  id: string;
  max_input_tokens?: number | null;
  max_output_tokens?: number | null;
  profile?: Record<string, unknown> | null;
  release_stage?: "stable" | "experimental" | "operator_defined";
  server_id?: string | null;
  tier: WireModelTier;
}

export interface ProviderCatalog {
  default_model_id: string;
  models: CatalogModelEntry[];
  provider: string;
}

export interface ModelsCatalogResponse {
  contract_version: ContractVersion;
  providers: ProviderCatalog[];
}

export interface WireModelProfile {
  beta_headers?: Record<string, unknown>[];
  image_generation?: boolean;
  image_input?: boolean;
  image_tool_results?: boolean;
  inline_video?: boolean;
  model_family: string;
  params_schema: unknown;
  realtime?: boolean;
  reasoning_effort_levels?: ("none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")[] | null;
  release_stage?: "stable" | "experimental" | "operator_defined";
  supports_mid_conversation_system_messages?: boolean;
  supports_reasoning: boolean;
  supports_temperature: boolean;
  supports_thinking: boolean;
  supports_web_search?: boolean;
  vision?: boolean;
}

export interface WireAssistantImageRef {
  blob_ref: BlobRef;
  height: number;
  image_id: AssistantImageId;
  media_type: string;
  width: number;
}

export interface WireGenerateImageRequest {
  count: number;
  format: "auto" | "png" | "jpeg" | "webp";
  intent: Record<string, unknown>;
  provider_params?: unknown;
  quality: "auto" | "low" | "medium" | "high";
  size: Record<string, unknown>;
  target: Record<string, unknown>;
}

export interface WireGenerateImageExecutionPlan {
  backend: "hosted_tool" | "provider_api" | "native_model";
  capabilities: Record<string, unknown>;
  max_count: number;
  provider: string;
  provider_plan?: unknown;
  requires_scoped_override: boolean;
}

export interface WireImageGenerationToolResult {
  images?: Record<string, unknown>[];
  native_metadata: ProviderImageMetadata;
  operation_id: string;
  provider_text: Record<string, unknown>;
  revised_prompt: RevisedPromptDisposition;
  terminal: Record<string, unknown>;
  warnings?: Record<string, unknown>[];
}

export interface WireAuthBindingRef {
  binding: BindingId;
  profile?: ProfileId | null;
  realm: RealmId;
}

export interface WireBackendProfile {
  backend_kind: string;
  base_url?: string | null;
  id: string;
  options?: unknown;
  prompt_cache_applicable?: boolean | null;
  provider: string;
}

export interface WireAuthProfile {
  auth_method: string;
  id: string;
  provider: string;
  source_kind: string;
}

export interface WireProviderBinding {
  allow_auth_override?: boolean;
  auth_profile: string;
  backend_profile: string;
  credential_account?: string | null;
  default_model?: string | null;
  id: string;
  require_metadata_account?: boolean;
  require_metadata_workspace?: boolean;
}

export interface WireRealmConnectionSet {
  auth_profiles: Record<string, WireAuthProfile>;
  backends: Record<string, WireBackendProfile>;
  bindings: Record<string, WireProviderBinding>;
  default_binding?: string | null;
  realm_id: string;
}

export interface WireBindingIdentity {
  auth_binding: WireAuthBindingRef;
  binding_id: string;
  realm_id: string;
}

export interface WireAuthProfileCreated {
  auth_binding: WireAuthBindingRef;
  auth_method: string;
  binding_id: string;
  profile_id: string;
  provider: string;
  realm_id: string;
  stored: boolean;
}

export interface WireAuthProfileDetail {
  auth_binding: WireAuthBindingRef;
  auth_profile: WireAuthProfile;
  binding_id: string;
  profile_id: string;
}

export interface WireAuthProfileCleared {
  auth_binding: WireAuthBindingRef;
  binding_id: string;
  cleared: boolean;
  profile_id: string;
  realm_id: string;
}

export interface WireMcpAuthStatus {
  account_id?: string | null;
  account_verification: "verified" | "unverified" | "legacy";
  attempt?: WireMcpAuthAttempt | null;
  expires_at?: string | null;
  mcp: WireMcpAuthTarget;
  phase: "authorized" | "reauth_required" | "authorization_required";
}

export interface WireLoginStartProviderLoginStart {
  authorize_url: string;
  host_attempt_handle?: string | null;
  redirect_uri: string;
  state: string;
  provider: "anthropic" | "openai" | "google" | "copilot";
}

export interface WireLoginStartMcpLoginStart {
  authorize_url: string;
  host_attempt_handle?: string | null;
  redirect_uri: string;
  state: string;
  attempt_ref?: string | null;
  disposition: "started" | "joined";
  mcp: WireMcpAuthTarget;
}

export interface WireLoginStartConnectorSlotTarget {
  authorize_url: string;
  host_attempt_handle?: string | null;
  redirect_uri: string;
  state: string;
  connector: WireConnectorSlot;
}

export type WireLoginStart = WireLoginStartProviderLoginStart | WireLoginStartMcpLoginStart | WireLoginStartConnectorSlotTarget;

export interface WireLoginReadyProviderLoginReady {
  expires_at?: string | null;
  has_refresh_token: boolean;
  scopes: string[];
  state?: string | null;
  auth_binding: WireAuthBindingRef;
  binding_id: string;
  profile_id: string;
  provider: "anthropic" | "openai" | "google" | "copilot";
  realm_id: string;
}

export interface WireLoginReadyMcpLoginReady {
  expires_at?: string | null;
  has_refresh_token: boolean;
  scopes: string[];
  state?: string | null;
  account_id?: string | null;
  account_verification: "verified" | "unverified" | "legacy";
  mcp: WireMcpAuthTarget;
}

export interface WireLoginReadyConnectorLoginReady {
  expires_at?: string | null;
  has_refresh_token: boolean;
  scopes: string[];
  state?: string | null;
  connector: WireConnectorSlot;
  scope_evidence: WireScopeEvidence;
  verified_account: WireConnectorVerifiedAccount;
}

export type WireLoginReady = WireLoginReadyProviderLoginReady | WireLoginReadyMcpLoginReady | WireLoginReadyConnectorLoginReady;

export interface WireDeviceStart {
  device_code: string;
  expires_in: number;
  interval: number;
  provider: "anthropic" | "openai" | "google" | "copilot";
  user_code: string;
  verification_uri: string;
  verification_uri_complete?: string | null;
}

export interface WireRealmSummary {
  auth_profile_count: number;
  backend_count: number;
  binding_count: number;
  default_binding?: string | null;
  realm_id: string;
}

export interface WireRealmList {
  realms: WireRealmSummary[];
}

export interface WireAuthProfilesList {
  auth_profiles: WireAuthProfile[];
  backend_profiles: WireBackendProfile[];
  bindings: WireProviderBinding[];
  realm_id: string;
}

export interface WireAuthStatus {
  account_id?: string | null;
  auth_method: string;
  expires_at?: string | null;
  last_error?: Record<string, unknown> | null;
  last_refresh_at?: string | null;
  profile_id: string;
  provider: string;
  state: "valid" | "expiring" | "expired" | "reauth_required" | "refresh_failed" | "released" | "absent" | "missing_credential";
}

export interface WireAuthStatusDetail {
  account_id?: string | null;
  auth_binding: WireAuthBindingRef;
  auth_method: string;
  binding_id: string;
  credential_observation?: "not_observed" | "owner_busy" | "pending" | "denied" | "interaction_required" | "unavailable" | null;
  expires_at?: string | null;
  has_refresh_token: boolean;
  last_refresh_at?: string | null;
  profile_id: string;
  provider: string;
  realm_id: string;
  state: "valid" | "expiring" | "expired" | "reauth_required" | "refresh_failed" | "released" | "absent" | "missing_credential";
}

export interface WireAuthErrorMissingSecret {
  kind: "missing_secret";
}

export interface WireAuthErrorUnsupportedCombination {
  auth: string;
  backend: string;
  kind: "unsupported_combination";
}

export interface WireAuthErrorMissingRequiredMetadata {
  field: string;
  kind: "missing_required_metadata";
}

export interface WireAuthErrorWorkspaceMismatch {
  kind: "workspace_mismatch";
}

export interface WireAuthErrorExpired {
  kind: "expired";
}

export interface WireAuthErrorStaleCredential {
  kind: "stale_credential";
}

export interface WireAuthErrorRefreshRequired {
  kind: "refresh_required";
}

export interface WireAuthErrorLeaseAbsent {
  kind: "lease_absent";
}

export interface WireAuthErrorUserReauthRequired {
  kind: "user_reauth_required";
}

export interface WireAuthErrorRefreshFailed {
  detail: string;
  kind: "refresh_failed";
}

export interface WireAuthErrorResolveRequired {
  detail: string;
  kind: "resolve_required";
}

export interface WireAuthErrorInteractiveLoginRequired {
  kind: "interactive_login_required";
}

export interface WireAuthErrorHostOwnedUnavailable {
  kind: "host_owned_unavailable";
}

export interface WireAuthErrorIo {
  detail: string;
  kind: "io";
}

export interface WireAuthErrorOther {
  detail: string;
  kind: "other";
}

export interface WireAuthErrorCredentialAccessDenied {
  kind: "credential_access_denied";
}

export interface WireAuthErrorCredentialInteractionRequired {
  kind: "credential_interaction_required";
}

export interface WireAuthErrorCredentialAccessPending {
  kind: "credential_access_pending";
}

export interface WireAuthErrorCredentialStoreUnavailable {
  detail: string;
  kind: "credential_store_unavailable";
}

export interface WireAuthErrorSourceUnavailable {
  detail: string;
  kind: "source_unavailable";
}

export type WireAuthError = WireAuthErrorMissingSecret | WireAuthErrorUnsupportedCombination | WireAuthErrorMissingRequiredMetadata | WireAuthErrorWorkspaceMismatch | WireAuthErrorExpired | WireAuthErrorStaleCredential | WireAuthErrorRefreshRequired | WireAuthErrorLeaseAbsent | WireAuthErrorUserReauthRequired | WireAuthErrorRefreshFailed | WireAuthErrorResolveRequired | WireAuthErrorInteractiveLoginRequired | WireAuthErrorHostOwnedUnavailable | WireAuthErrorIo | WireAuthErrorOther | WireAuthErrorCredentialAccessDenied | WireAuthErrorCredentialInteractionRequired | WireAuthErrorCredentialAccessPending | WireAuthErrorCredentialStoreUnavailable | WireAuthErrorSourceUnavailable;

export type WireProvider = "anthropic" | "openai" | "gemini" | "self_hosted" | "other" | "unknown";

export interface WireProviderMetaAnthropic {
  provider: "anthropic";
  signature: string;
}

export interface WireProviderMetaAnthropicRedacted {
  data: string;
  provider: "anthropic_redacted";
}

export interface WireProviderMetaAnthropicCompaction {
  content: string;
  provider: "anthropic_compaction";
}

export interface WireProviderMetaGemini {
  provider: "gemini";
  thoughtSignature: string;
}

export interface WireProviderMetaGeminiFunctionCall {
  provider: "gemini_function_call";
  provider_id: string;
  thoughtSignature?: string | null;
}

export interface WireProviderMetaOpenAi {
  encrypted_content?: string | null;
  id: string;
  phase?: string | null;
  provider: "open_ai";
  response_id?: string | null;
}

export interface WireProviderMetaOpenAiResponse {
  provider: "open_ai_response";
  response_id: string;
}

export interface WireProviderMetaOpenAiAssistantMessage {
  id: string;
  phase?: OpenAiAssistantPhase | null;
  provider: "open_ai_assistant_message";
  response_id?: string | null;
}

export interface WireProviderMetaUnknown {
  provider: "unknown";
}

export type WireProviderMeta = WireProviderMetaAnthropic | WireProviderMetaAnthropicRedacted | WireProviderMetaAnthropicCompaction | WireProviderMetaGemini | WireProviderMetaGeminiFunctionCall | WireProviderMetaOpenAi | WireProviderMetaOpenAiResponse | WireProviderMetaOpenAiAssistantMessage | WireProviderMetaUnknown;

export interface WireTranscriptSourceSpoken {
  kind: "spoken";
}

export interface WireTranscriptSourceSpokenUnmeasured {
  kind: "spoken_unmeasured";
}

export interface WireTranscriptSourceUnknown {
  debug: string;
  kind: "unknown";
}

export type WireTranscriptSource = WireTranscriptSourceSpoken | WireTranscriptSourceSpokenUnmeasured | WireTranscriptSourceUnknown;

export interface WireAssistantBlockText {
  block_type: "text";
  data: { meta?: WireProviderMeta | null; text: string };
}

export interface WireAssistantBlockTranscript {
  block_type: "transcript";
  data: { meta?: WireProviderMeta | null; source: WireTranscriptSource; text: string };
}

export interface WireAssistantBlockReasoning {
  block_type: "reasoning";
  data: { meta?: WireProviderMeta | null; text?: string };
}

export interface WireAssistantBlockToolUse {
  block_type: "tool_use";
  data: { args: unknown; id: string; meta?: WireProviderMeta | null; name: string };
}

export interface WireAssistantBlockServerToolContent {
  block_type: "server_tool_content";
  data: { content: unknown; id?: string | null; kind: WireServerToolKind; meta?: WireProviderMeta | null };
}

export interface WireAssistantBlockImage {
  block_type: "image";
  data: { blob_ref: BlobRef; height: number; image_id: AssistantImageId; media_type: string; meta: ProviderImageMetadata; revised_prompt: RevisedPromptDisposition; width: number };
}

export interface WireAssistantBlockUnknown {
  block_type: "unknown";
}

export type WireAssistantBlock = WireAssistantBlockText | WireAssistantBlockTranscript | WireAssistantBlockReasoning | WireAssistantBlockToolUse | WireAssistantBlockServerToolContent | WireAssistantBlockImage | WireAssistantBlockUnknown;

export interface TranscriptRewriteReason {
  kind: string;
  note?: string | null;
}

export interface CompactionRewriteRange {
  end: number;
  start: number;
}

export interface TranscriptEditRewriteRange {
  end: number;
  start: number;
}

export interface TranscriptRewriteSelectionMessageRange {
  end: number;
  start: number;
  type: "message_range";
}

export interface TranscriptRewriteSelectionEditMessageRange {
  range: TranscriptEditRewriteRange;
  type: "edit_message_range";
}

export interface TranscriptRewriteSelectionCompactionMessageRange {
  range: CompactionRewriteRange;
  type: "compaction_message_range";
}

export type TranscriptRewriteSelection = TranscriptRewriteSelectionMessageRange | TranscriptRewriteSelectionEditMessageRange | TranscriptRewriteSelectionCompactionMessageRange;

export type AssistantMessageId = string;

export type BackgroundJobTerminalStatus = "completed" | "failed" | "aborted" | "cancelled" | "retired" | "terminated";

export type CommsNoticeKind = string;

export type ForkNoticeKind = "transcript" | "prompt_context";

export interface MobMemberBinding {
  member: string;
  mob_id: string;
  role: string;
}

export interface ForkNoticeSource {
  member?: MobMemberBinding | null;
  session_id?: string | null;
}

export type ForkNoticeSystemPrompt = "not_carried" | "not_applicable";

export type ForkToolsNotComparedReason = "source_not_live" | "placed_source" | "member_host_unsupported" | "seed_unreadable";

export interface ForkNoticeToolsCompared {
  added?: ToolName[];
  comparison: "compared";
  omitted?: number;
  removed?: ToolName[];
}

export interface ForkNoticeToolsNotCompared {
  comparison: "not_compared";
  reason: ForkToolsNotComparedReason;
}

export type ForkNoticeTools = ForkNoticeToolsCompared | ForkNoticeToolsNotCompared;

export interface InstructionKeyRef {
  key: string;
  namespace: string;
}

export interface ForkBoundaryNotice {
  child_session_id: string;
  earlier_rows_omitted?: number;
  fork: ForkNoticeKind;
  injected_rows_carried?: number;
  injected_rows_removed?: number;
  instructions_added?: InstructionKeyRef[];
  instructions_carried?: InstructionKeyRef[];
  instructions_removed?: InstructionKeyRef[];
  skills_carried?: SkillKey[];
  skills_removed?: SkillKey[];
  source: ForkNoticeSource;
  source_system_prompt: ForkNoticeSystemPrompt;
  summary: string;
  tools: ForkNoticeTools;
}

export type InteractionId = string;

export type InterruptedInputKind = "prompt" | "peer" | "flow_step" | "external_event" | "continuation" | "operation" | "unknown";

export interface InterruptedToolRunDispositionInputsSettled {
  inputs: number;
  kind: "inputs_settled";
  unrestored?: InterruptedInputKind[];
}

export interface InterruptedToolRunDispositionRunCompleted {
  kind: "run_completed";
}

export interface InterruptedToolRunDispositionUnknown {
  kind: "unknown";
}

export type InterruptedToolRunDisposition = InterruptedToolRunDispositionInputsSettled | InterruptedToolRunDispositionRunCompleted | InterruptedToolRunDispositionUnknown;

export type SystemNoticeDirection = "incoming" | "outgoing" | "internal";

export interface ToolProcessCessationNeverStarted {
  kind: "never_started";
}

export interface ToolProcessCessationAlreadyExited {
  kind: "already_exited";
}

export interface ToolProcessCessationGroupReassigned {
  kind: "group_reassigned";
}

export interface ToolProcessCessationKilledByRecovery {
  kind: "killed_by_recovery";
  members: number;
}

export interface ToolProcessCessationPriorEnvironmentEnded {
  kind: "prior_environment_ended";
}

export interface ToolProcessCessationExitedBeforeCommit {
  kind: "exited_before_commit";
}

export interface ToolProcessCessationForeignIncarnationEnded {
  kind: "foreign_incarnation_ended";
}

export interface ToolProcessCessationUnknown {
  kind: "unknown";
}

export type ToolProcessCessation = ToolProcessCessationNeverStarted | ToolProcessCessationAlreadyExited | ToolProcessCessationGroupReassigned | ToolProcessCessationKilledByRecovery | ToolProcessCessationPriorEnvironmentEnded | ToolProcessCessationExitedBeforeCommit | ToolProcessCessationForeignIncarnationEnded | ToolProcessCessationUnknown;

export interface ToolProcessSpawnerShellCall {
  kind: "shell_call";
}

export interface ToolProcessSpawnerBackgroundJob {
  job_id: string;
  kind: "background_job";
}

export interface ToolProcessSpawnerMonitor {
  job_id: string;
  kind: "monitor";
}

export interface ToolProcessSpawnerCommandHook {
  hook_id: string;
  kind: "command_hook";
}

export interface ToolProcessSpawnerUnknown {
  kind: "unknown";
}

export type ToolProcessSpawner = ToolProcessSpawnerShellCall | ToolProcessSpawnerBackgroundJob | ToolProcessSpawnerMonitor | ToolProcessSpawnerCommandHook | ToolProcessSpawnerUnknown;

export interface SystemNoticeBlockComms {
  content?: ContentBlock[];
  delivery_id?: InteractionId | null;
  direction: SystemNoticeDirection;
  in_reply_to?: InteractionId | null;
  intent?: string | null;
  kind: CommsNoticeKind;
  payload?: unknown;
  peer?: SystemNoticePeer | null;
  request_id?: string | null;
  sender_taint?: SenderContentTaint | null;
  status?: string | null;
  summary?: string | null;
  type: "comms";
}

export interface SystemNoticeBlockExternalEvent {
  body?: string | null;
  content?: ContentBlock[];
  event_type: string;
  payload?: unknown;
  source: string;
  summary?: string | null;
  type: "external_event";
}

export interface SystemNoticeBlockToolConfig {
  payload: ToolConfigChangedPayload;
  type: "tool_config";
}

export interface SystemNoticeBlockMcp {
  confinement_refusal?: ConfinementRefusal | null;
  detail?: string | null;
  operation?: ToolConfigChangeOperation | null;
  pending_sources?: string[];
  persisted?: boolean;
  phase?: ExternalToolDeltaPhase | null;
  server_id?: string | null;
  settled?: boolean;
  type: "mcp";
}

export interface SystemNoticeBlockBackgroundJob {
  detail?: string | null;
  display_name?: string | null;
  job_id: string;
  persisted?: boolean;
  status: BackgroundJobTerminalStatus;
  type: "background_job";
}

export interface SystemNoticeBlockAuth {
  binding?: string | null;
  detail?: string | null;
  state: string;
  type: "auth";
}

export interface SystemNoticeBlockRuntimeNotice {
  category: string;
  content?: ContentBlock[];
  detail?: string | null;
  payload?: unknown;
  type: "runtime_notice";
}

export interface SystemNoticeBlockToolProcessInterrupted {
  assistant_message_id?: AssistantMessageId | null;
  cessation: ToolProcessCessation;
  disposition: InterruptedToolRunDisposition;
  run_id: RunId;
  spawner: ToolProcessSpawner;
  tool_call_id?: string | null;
  type: "tool_process_interrupted";
}

export interface SystemNoticeBlockForkBoundary {
  child_session_id: string;
  earlier_rows_omitted?: number;
  fork: ForkNoticeKind;
  injected_rows_carried?: number;
  injected_rows_removed?: number;
  instructions_added?: InstructionKeyRef[];
  instructions_carried?: InstructionKeyRef[];
  instructions_removed?: InstructionKeyRef[];
  skills_carried?: SkillKey[];
  skills_removed?: SkillKey[];
  source: ForkNoticeSource;
  source_system_prompt: ForkNoticeSystemPrompt;
  summary: string;
  tools: ForkNoticeTools;
  type: "fork_boundary";
}

export interface SystemNoticeBlockUnknown {
  payload?: unknown;
  summary?: string | null;
  type: "unknown";
}

export type SystemNoticeBlock = SystemNoticeBlockComms | SystemNoticeBlockExternalEvent | SystemNoticeBlockToolConfig | SystemNoticeBlockMcp | SystemNoticeBlockBackgroundJob | SystemNoticeBlockAuth | SystemNoticeBlockRuntimeNotice | SystemNoticeBlockToolProcessInterrupted | SystemNoticeBlockForkBoundary | SystemNoticeBlockUnknown;

export type SystemNoticeKind = "generic" | "comms" | "external_event" | "mcp_pending" | "mcp" | "background_job" | "tool_scope" | "tool_scope_warning" | "auth_reauth_required" | "tool_process_recovery";

export type SystemPromptKey = string;

export type SystemPromptVersion = number;

export interface SystemPromptVersionIdentity {
  key: SystemPromptKey;
  version: SystemPromptVersion;
}

export type TranscriptUserRole = "conversational" | "compaction_summary" | "injected_context";

export type AssistantImageId = string;

export interface BlobRef {
  blob_id: BlobId;
  media_type: string;
}

export interface GeminiImageMetadata {
  continuity_ref?: string | null;
  response_id?: string | null;
  target_model: string;
}

export interface OpenAiImageMetadata {
  image_generation_call_id?: string | null;
  response_id?: string | null;
  target_model: string;
}

export interface ProviderImageMetadataNotEmitted {
  provider: "not_emitted";
}

export interface ProviderImageMetadataOpenai {
  image_generation_call_id?: string | null;
  response_id?: string | null;
  target_model: string;
  provider: "openai";
}

export interface ProviderImageMetadataGemini {
  continuity_ref?: string | null;
  response_id?: string | null;
  target_model: string;
  provider: "gemini";
}

export type ProviderImageMetadata = ProviderImageMetadataNotEmitted | ProviderImageMetadataOpenai | ProviderImageMetadataGemini;

export interface PromptText {
  content: string;
}

export type RevisedPromptSource = "provider" | "meerkat_projection";

export interface RevisedPromptDispositionNotRequested {
  disposition: "not_requested";
}

export interface RevisedPromptDispositionUnsupportedByBackend {
  disposition: "unsupported_by_backend";
}

export interface RevisedPromptDispositionUnchanged {
  disposition: "unchanged";
}

export interface RevisedPromptDispositionRevised {
  disposition: "revised";
  source: RevisedPromptSource;
  text: PromptText;
}

export type RevisedPromptDisposition = RevisedPromptDispositionNotRequested | RevisedPromptDispositionUnsupportedByBackend | RevisedPromptDispositionUnchanged | RevisedPromptDispositionRevised;

export type OpenAiAssistantPhase = "commentary" | "final_answer";

export interface WireServerToolKindWebSearch {
  kind: "web_search";
}

export interface WireServerToolKindGoogleSearch {
  kind: "google_search";
}

export interface WireServerToolKindProviderNative {
  kind: "provider_native";
  name: string;
}

export interface WireServerToolKindUnknown {
  debug: string;
  kind: "unknown";
}

export type WireServerToolKind = WireServerToolKindWebSearch | WireServerToolKindGoogleSearch | WireServerToolKindProviderNative | WireServerToolKindUnknown;

export interface TranscriptRewriteMessageSystem {
  content: string;
  created_at?: string | null;
  prompt_version?: SystemPromptVersionIdentity | null;
  role: "system";
}

export interface TranscriptRewriteMessageSystemNotice {
  blocks?: SystemNoticeBlock[];
  body?: string | null;
  created_at?: string | null;
  kind: SystemNoticeKind;
  role: "system_notice";
}

export interface TranscriptRewriteMessageUser {
  content: WireContentInput;
  created_at?: string | null;
  role: "user";
  transcript_role?: TranscriptUserRole;
}

export interface TranscriptRewriteMessageBlockAssistant {
  blocks: WireAssistantBlock[];
  created_at?: string | null;
  role: "block_assistant";
  stop_reason?: WireStopReason | null;
}

export interface TranscriptRewriteMessageToolResults {
  created_at?: string | null;
  results: WireToolResult[];
  role: "tool_results";
}

export type TranscriptRewriteMessage = TranscriptRewriteMessageSystem | TranscriptRewriteMessageSystemNotice | TranscriptRewriteMessageUser | TranscriptRewriteMessageBlockAssistant | TranscriptRewriteMessageToolResults;

export interface WireTranscriptReplacementMessage {
  message: TranscriptRewriteMessage;
  type: "message";
}

export interface WireTranscriptReplacementUserContentBlock {
  block: WireContentBlock;
  block_index: number;
  type: "user_content_block";
}

export interface WireTranscriptReplacementAssistantBlock {
  block: WireAssistantBlock;
  block_index: number;
  type: "assistant_block";
}

export interface WireTranscriptReplacementToolResultContentBlock {
  block: WireContentBlock;
  block_index: number;
  result_index: number;
  type: "tool_result_content_block";
}

export type WireTranscriptReplacement = WireTranscriptReplacementMessage | WireTranscriptReplacementUserContentBlock | WireTranscriptReplacementAssistantBlock | WireTranscriptReplacementToolResultContentBlock;

export interface WireImageOperationPhaseRequested {
  phase: "requested";
}

export interface WireImageOperationPhaseValidating {
  phase: "validating";
}

export interface WireImageOperationPhaseAwaitingApproval {
  approval_id: string;
  phase: "awaiting_approval";
}

export interface WireImageOperationPhasePlanResolved {
  phase: "plan_resolved";
}

export interface WireImageOperationPhaseProjectionSnapshotted {
  phase: "projection_snapshotted";
}

export interface WireImageOperationPhaseScopedOverrideActive {
  phase: "scoped_override_active";
}

export interface WireImageOperationPhaseProviderCallInFlight {
  phase: "provider_call_in_flight";
}

export interface WireImageOperationPhaseProviderResultCaptured {
  phase: "provider_result_captured";
}

export interface WireImageOperationPhaseBlobCommitPending {
  phase: "blob_commit_pending";
}

export interface WireImageOperationPhaseResultCommitted {
  phase: "result_committed";
}

export interface WireImageOperationPhaseRestoringScopedOverride {
  phase: "restoring_scoped_override";
}

export interface WireImageOperationPhaseTerminal {
  phase: "terminal";
  terminal: Record<string, unknown>;
}

export type WireImageOperationPhase = WireImageOperationPhaseRequested | WireImageOperationPhaseValidating | WireImageOperationPhaseAwaitingApproval | WireImageOperationPhasePlanResolved | WireImageOperationPhaseProjectionSnapshotted | WireImageOperationPhaseScopedOverrideActive | WireImageOperationPhaseProviderCallInFlight | WireImageOperationPhaseProviderResultCaptured | WireImageOperationPhaseBlobCommitPending | WireImageOperationPhaseResultCommitted | WireImageOperationPhaseRestoringScopedOverride | WireImageOperationPhaseTerminal;

export type SessionId = string;

export type LiveChannelId = string;

export interface LiveContextObservationId {
  channel_id: LiveChannelId;
  namespace: string;
  nonce: string;
}

export interface RealtimeMessageOrigin {
  canonical_row_sequence: number;
  channel_id: LiveChannelId;
  context_observation_id?: LiveContextObservationId | null;
  provider_item_ids?: string[];
  session_id: SessionId;
}

export interface WireSessionMessageSystem {
  content: string;
  created_at: string;
  identity?: Record<string, unknown> | null;
  instruction_activation?: InstructionActivationIdentity | null;
  instruction_entry?: Record<string, unknown> | unknown | null;
  prompt_version?: SystemPromptVersionIdentity | null;
  retired_instruction_body?: Record<string, unknown> | unknown | null;
  role: "system";
}

export interface WireSessionMessageSystemNotice {
  blocks?: SystemNoticeBlock[];
  body?: string | null;
  created_at: string;
  kind: SystemNoticeKind;
  role: "system_notice";
  runtime_origin?: Record<string, unknown> | null;
}

export interface WireSessionMessageUser {
  content: WireContentInput;
  created_at: string;
  interaction_id?: InteractionId | null;
  role: "user";
  run_id?: RunId | null;
  transcript_role?: TranscriptUserRole;
}

export interface WireSessionMessageBlockAssistant {
  assistant_message_id?: AssistantMessageId | null;
  blocks: WireAssistantBlock[];
  created_at: string;
  interaction_id?: InteractionId | null;
  realtime_origin?: RealtimeMessageOrigin | null;
  role: "block_assistant";
  run_id?: RunId | null;
  stop_reason?: WireStopReason | null;
}

export interface WireSessionMessageToolResults {
  created_at: string;
  results: WireToolResult[];
  role: "tool_results";
}

export type WireSessionMessage = WireSessionMessageSystem | WireSessionMessageSystemNotice | WireSessionMessageUser | WireSessionMessageBlockAssistant | WireSessionMessageToolResults;

export type WireHistoryRow = WireSessionMessage;

/** Fail-closed wire parser for WorkItem (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkItem(value: unknown): WorkItem {
  const data = expectWireObject(value, "WorkItem");
  return {
    cancelled_child_join_policy: expectWireEnum(requireWireField(data, "cancelled_child_join_policy", "WorkItem"), ["require_success", "propagate", "accept"], "WorkItem.cancelled_child_join_policy") as "require_success" | "propagate" | "accept",
    ...(data["claim"] === undefined || data["claim"] === null ? {} : { claim: parseWorkItemClaim(data["claim"]) }),
    completion_policy: parseWorkCompletionPolicy(requireWireField(data, "completion_policy", "WorkItem")),
    created_at: expectWireString(requireWireField(data, "created_at", "WorkItem"), "WorkItem.created_at"),
    ...(data["description"] === undefined || data["description"] === null ? {} : { description: expectWireString(data["description"], "WorkItem.description") }),
    ...(data["due_at"] === undefined || data["due_at"] === null ? {} : { due_at: expectWireString(data["due_at"], "WorkItem.due_at") }),
    ...(data["evidence_refs"] === undefined || data["evidence_refs"] === null ? {} : { evidence_refs: expectWireArray(data["evidence_refs"], "WorkItem.evidence_refs").map((entry) => parseWorkEvidenceRef(entry)) }),
    ...(data["external_refs"] === undefined || data["external_refs"] === null ? {} : { external_refs: expectWireArray(data["external_refs"], "WorkItem.external_refs").map((entry) => parseWorkItemExternalRef(entry)) }),
    failed_child_join_policy: expectWireEnum(requireWireField(data, "failed_child_join_policy", "WorkItem"), ["require_success", "propagate", "accept"], "WorkItem.failed_child_join_policy") as "require_success" | "propagate" | "accept",
    id: expectWireString(requireWireField(data, "id", "WorkItem"), "WorkItem.id"),
    ...(data["labels"] === undefined || data["labels"] === null ? {} : { labels: expectWireArray(data["labels"], "WorkItem.labels").map((entry) => expectWireString(entry, "WorkItem.labels[]")) }),
    machine_state: expectWireObject(requireWireField(data, "machine_state", "WorkItem"), "WorkItem.machine_state"),
    namespace: expectWireString(requireWireField(data, "namespace", "WorkItem"), "WorkItem.namespace"),
    ...(data["not_before"] === undefined || data["not_before"] === null ? {} : { not_before: expectWireString(data["not_before"], "WorkItem.not_before") }),
    ...(data["owner"] === undefined || data["owner"] === null ? {} : { owner: parseWorkItemOwner(data["owner"]) }),
    priority: expectWireEnum(requireWireField(data, "priority", "WorkItem"), ["low", "medium", "high"], "WorkItem.priority") as "low" | "medium" | "high",
    realm_id: expectWireString(requireWireField(data, "realm_id", "WorkItem"), "WorkItem.realm_id"),
    revision: expectWireInteger(requireWireField(data, "revision", "WorkItem"), "WorkItem.revision"),
    ...(data["snoozed_until"] === undefined || data["snoozed_until"] === null ? {} : { snoozed_until: expectWireString(data["snoozed_until"], "WorkItem.snoozed_until") }),
    status: expectWireEnum(requireWireField(data, "status", "WorkItem"), ["open", "in_progress", "blocked", "completed", "cancelled", "failed"], "WorkItem.status") as "open" | "in_progress" | "blocked" | "completed" | "cancelled" | "failed",
    ...(data["terminal_at"] === undefined || data["terminal_at"] === null ? {} : { terminal_at: expectWireString(data["terminal_at"], "WorkItem.terminal_at") }),
    title: expectWireString(requireWireField(data, "title", "WorkItem"), "WorkItem.title"),
    updated_at: expectWireString(requireWireField(data, "updated_at", "WorkItem"), "WorkItem.updated_at"),
  };
}

/** Fail-closed wire parser for WorkItemView (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkItemView(value: unknown): WorkItemView {
  const data = expectWireObject(value, "WorkItemView");
  return {
    cancelled_child_join_policy: expectWireEnum(requireWireField(data, "cancelled_child_join_policy", "WorkItemView"), ["require_success", "propagate", "accept"], "WorkItemView.cancelled_child_join_policy") as "require_success" | "propagate" | "accept",
    ...(data["claim"] === undefined || data["claim"] === null ? {} : { claim: parseWorkItemClaim(data["claim"]) }),
    completion_policy: parseWorkCompletionPolicy(requireWireField(data, "completion_policy", "WorkItemView")),
    created_at: expectWireString(requireWireField(data, "created_at", "WorkItemView"), "WorkItemView.created_at"),
    ...(data["description"] === undefined || data["description"] === null ? {} : { description: expectWireString(data["description"], "WorkItemView.description") }),
    ...(data["due_at"] === undefined || data["due_at"] === null ? {} : { due_at: expectWireString(data["due_at"], "WorkItemView.due_at") }),
    ...(data["evidence_refs"] === undefined || data["evidence_refs"] === null ? {} : { evidence_refs: expectWireArray(data["evidence_refs"], "WorkItemView.evidence_refs").map((entry) => parseWorkEvidenceRef(entry)) }),
    ...(data["external_refs"] === undefined || data["external_refs"] === null ? {} : { external_refs: expectWireArray(data["external_refs"], "WorkItemView.external_refs").map((entry) => parseWorkItemExternalRef(entry)) }),
    failed_child_join_policy: expectWireEnum(requireWireField(data, "failed_child_join_policy", "WorkItemView"), ["require_success", "propagate", "accept"], "WorkItemView.failed_child_join_policy") as "require_success" | "propagate" | "accept",
    ...(data["finish_by"] === undefined || data["finish_by"] === null ? {} : { finish_by: expectWireString(data["finish_by"], "WorkItemView.finish_by") }),
    id: expectWireString(requireWireField(data, "id", "WorkItemView"), "WorkItemView.id"),
    ...(data["labels"] === undefined || data["labels"] === null ? {} : { labels: expectWireArray(data["labels"], "WorkItemView.labels").map((entry) => expectWireString(entry, "WorkItemView.labels[]")) }),
    machine_state: expectWireObject(requireWireField(data, "machine_state", "WorkItemView"), "WorkItemView.machine_state"),
    namespace: expectWireString(requireWireField(data, "namespace", "WorkItemView"), "WorkItemView.namespace"),
    ...(data["not_before"] === undefined || data["not_before"] === null ? {} : { not_before: expectWireString(data["not_before"], "WorkItemView.not_before") }),
    ...(data["owner"] === undefined || data["owner"] === null ? {} : { owner: parseWorkItemOwner(data["owner"]) }),
    priority: expectWireEnum(requireWireField(data, "priority", "WorkItemView"), ["low", "medium", "high"], "WorkItemView.priority") as "low" | "medium" | "high",
    realm_id: expectWireString(requireWireField(data, "realm_id", "WorkItemView"), "WorkItemView.realm_id"),
    revision: expectWireInteger(requireWireField(data, "revision", "WorkItemView"), "WorkItemView.revision"),
    ...(data["snoozed_until"] === undefined || data["snoozed_until"] === null ? {} : { snoozed_until: expectWireString(data["snoozed_until"], "WorkItemView.snoozed_until") }),
    status: expectWireEnum(requireWireField(data, "status", "WorkItemView"), ["open", "in_progress", "blocked", "completed", "cancelled", "failed"], "WorkItemView.status") as "open" | "in_progress" | "blocked" | "completed" | "cancelled" | "failed",
    ...(data["terminal_at"] === undefined || data["terminal_at"] === null ? {} : { terminal_at: expectWireString(data["terminal_at"], "WorkItemView.terminal_at") }),
    title: expectWireString(requireWireField(data, "title", "WorkItemView"), "WorkItemView.title"),
    updated_at: expectWireString(requireWireField(data, "updated_at", "WorkItemView"), "WorkItemView.updated_at"),
    ...(data["wait_note"] === undefined || data["wait_note"] === null ? {} : { wait_note: parseWorkWaitNote(data["wait_note"]) }),
  };
}

/** Fail-closed wire parser for WorkWaitNote (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkWaitNote(value: unknown): WorkWaitNote {
  const data = expectWireObject(value, "WorkWaitNote");
  return {
    reason: expectWireString(requireWireField(data, "reason", "WorkWaitNote"), "WorkWaitNote.reason"),
    resume_when: expectWireString(requireWireField(data, "resume_when", "WorkWaitNote"), "WorkWaitNote.resume_when"),
  };
}

/** Fail-closed wire parser for WorkEdge (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkEdge(value: unknown): WorkEdge {
  const data = expectWireObject(value, "WorkEdge");
  return {
    created_at: expectWireString(requireWireField(data, "created_at", "WorkEdge"), "WorkEdge.created_at"),
    from_id: expectWireString(requireWireField(data, "from_id", "WorkEdge"), "WorkEdge.from_id"),
    kind: parseWorkEdgeKind(requireWireField(data, "kind", "WorkEdge")),
    namespace: expectWireString(requireWireField(data, "namespace", "WorkEdge"), "WorkEdge.namespace"),
    realm_id: expectWireString(requireWireField(data, "realm_id", "WorkEdge"), "WorkEdge.realm_id"),
    to_id: expectWireString(requireWireField(data, "to_id", "WorkEdge"), "WorkEdge.to_id"),
  };
}

/** Fail-closed wire parser for WorkGraphEvent (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkGraphEvent(value: unknown): WorkGraphEvent {
  const data = expectWireObject(value, "WorkGraphEvent");
  return {
    at: expectWireString(requireWireField(data, "at", "WorkGraphEvent"), "WorkGraphEvent.at"),
    ...(data["facts"] === undefined || data["facts"] === null ? {} : { facts: expectWireArray(data["facts"], "WorkGraphEvent.facts") }),
    ...(data["item_id"] === undefined || data["item_id"] === null ? {} : { item_id: expectWireString(data["item_id"], "WorkGraphEvent.item_id") }),
    kind: parseWorkGraphEventKind(requireWireField(data, "kind", "WorkGraphEvent")),
    namespace: expectWireString(requireWireField(data, "namespace", "WorkGraphEvent"), "WorkGraphEvent.namespace"),
    ...(data["payload"] === undefined || data["payload"] === null ? {} : { payload: data["payload"] }),
    realm_id: expectWireString(requireWireField(data, "realm_id", "WorkGraphEvent"), "WorkGraphEvent.realm_id"),
    ...(data["seq"] === undefined || data["seq"] === null ? {} : { seq: expectWireInteger(data["seq"], "WorkGraphEvent.seq") }),
  };
}

/** Fail-closed wire parser for WorkGraphItemsResponse (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkGraphItemsResponse(value: unknown): WorkGraphItemsResponse {
  const data = expectWireObject(value, "WorkGraphItemsResponse");
  return {
    ...(data["anchor_event_seq"] === undefined || data["anchor_event_seq"] === null ? {} : { anchor_event_seq: expectWireInteger(data["anchor_event_seq"], "WorkGraphItemsResponse.anchor_event_seq") }),
    ...(data["changed_since_anchor"] === undefined || data["changed_since_anchor"] === null ? {} : { changed_since_anchor: expectWireBoolean(data["changed_since_anchor"], "WorkGraphItemsResponse.changed_since_anchor") }),
    items: expectWireArray(requireWireField(data, "items", "WorkGraphItemsResponse"), "WorkGraphItemsResponse.items").map((entry) => parseWorkItem(entry)),
    ...(data["next_cursor"] === undefined || data["next_cursor"] === null ? {} : { next_cursor: expectWireString(data["next_cursor"], "WorkGraphItemsResponse.next_cursor") }),
    ...(data["total_items"] === undefined || data["total_items"] === null ? {} : { total_items: expectWireInteger(data["total_items"], "WorkGraphItemsResponse.total_items") }),
    ...(data["truncated"] === undefined || data["truncated"] === null ? {} : { truncated: expectWireBoolean(data["truncated"], "WorkGraphItemsResponse.truncated") }),
  };
}

/** Fail-closed wire parser for WorkGraphEventsResponse (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkGraphEventsResponse(value: unknown): WorkGraphEventsResponse {
  const data = expectWireObject(value, "WorkGraphEventsResponse");
  return {
    ...(data["event_high_water_mark"] === undefined || data["event_high_water_mark"] === null ? {} : { event_high_water_mark: expectWireInteger(data["event_high_water_mark"], "WorkGraphEventsResponse.event_high_water_mark") }),
    events: expectWireArray(requireWireField(data, "events", "WorkGraphEventsResponse"), "WorkGraphEventsResponse.events").map((entry) => parseWorkGraphEvent(entry)),
    ...(data["next_after_seq"] === undefined || data["next_after_seq"] === null ? {} : { next_after_seq: expectWireInteger(data["next_after_seq"], "WorkGraphEventsResponse.next_after_seq") }),
    ...(data["truncated"] === undefined || data["truncated"] === null ? {} : { truncated: expectWireBoolean(data["truncated"], "WorkGraphEventsResponse.truncated") }),
  };
}

/** Fail-closed wire parser for WorkGraphFeedPage (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkGraphFeedPage(value: unknown): WorkGraphFeedPage {
  const data = expectWireObject(value, "WorkGraphFeedPage");
  return {
    ...(data["event_high_water_mark"] === undefined || data["event_high_water_mark"] === null ? {} : { event_high_water_mark: expectWireInteger(data["event_high_water_mark"], "WorkGraphFeedPage.event_high_water_mark") }),
    events: expectWireArray(requireWireField(data, "events", "WorkGraphFeedPage"), "WorkGraphFeedPage.events").map((entry) => parseWorkGraphEventRecord(entry)),
    ...(data["next_after_seq"] === undefined || data["next_after_seq"] === null ? {} : { next_after_seq: expectWireInteger(data["next_after_seq"], "WorkGraphFeedPage.next_after_seq") }),
    ...(data["truncated"] === undefined || data["truncated"] === null ? {} : { truncated: expectWireBoolean(data["truncated"], "WorkGraphFeedPage.truncated") }),
  };
}

/** Fail-closed wire parser for WorkGraphSnapshot (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkGraphSnapshot(value: unknown): WorkGraphSnapshot {
  const data = expectWireObject(value, "WorkGraphSnapshot");
  return {
    all_namespaces: expectWireBoolean(requireWireField(data, "all_namespaces", "WorkGraphSnapshot"), "WorkGraphSnapshot.all_namespaces"),
    ...(data["anchor_event_seq"] === undefined || data["anchor_event_seq"] === null ? {} : { anchor_event_seq: expectWireInteger(data["anchor_event_seq"], "WorkGraphSnapshot.anchor_event_seq") }),
    ...(data["attention"] === undefined || data["attention"] === null ? {} : { attention: expectWireArray(data["attention"], "WorkGraphSnapshot.attention").map((entry) => parseWorkAttentionBinding(entry)) }),
    captured_at: expectWireString(requireWireField(data, "captured_at", "WorkGraphSnapshot"), "WorkGraphSnapshot.captured_at"),
    ...(data["changed_since_anchor"] === undefined || data["changed_since_anchor"] === null ? {} : { changed_since_anchor: expectWireBoolean(data["changed_since_anchor"], "WorkGraphSnapshot.changed_since_anchor") }),
    edges: expectWireArray(requireWireField(data, "edges", "WorkGraphSnapshot"), "WorkGraphSnapshot.edges").map((entry) => parseWorkEdge(entry)),
    ...(data["event_high_water_mark"] === undefined || data["event_high_water_mark"] === null ? {} : { event_high_water_mark: expectWireInteger(data["event_high_water_mark"], "WorkGraphSnapshot.event_high_water_mark") }),
    items: expectWireArray(requireWireField(data, "items", "WorkGraphSnapshot"), "WorkGraphSnapshot.items").map((entry) => parseWorkItem(entry)),
    ...(data["namespace"] === undefined || data["namespace"] === null ? {} : { namespace: expectWireString(data["namespace"], "WorkGraphSnapshot.namespace") }),
    ...(data["next_cursor"] === undefined || data["next_cursor"] === null ? {} : { next_cursor: expectWireString(data["next_cursor"], "WorkGraphSnapshot.next_cursor") }),
    ready_item_ids: expectWireArray(requireWireField(data, "ready_item_ids", "WorkGraphSnapshot"), "WorkGraphSnapshot.ready_item_ids").map((entry) => expectWireString(entry, "WorkGraphSnapshot.ready_item_ids[]")),
    realm_id: expectWireString(requireWireField(data, "realm_id", "WorkGraphSnapshot"), "WorkGraphSnapshot.realm_id"),
    ...(data["total_items"] === undefined || data["total_items"] === null ? {} : { total_items: expectWireInteger(data["total_items"], "WorkGraphSnapshot.total_items") }),
    ...(data["truncated"] === undefined || data["truncated"] === null ? {} : { truncated: expectWireBoolean(data["truncated"], "WorkGraphSnapshot.truncated") }),
  };
}

/** Fail-closed wire parser for WorkItemsResult (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkItemsResult(value: unknown): WorkItemsResult {
  const data = expectWireObject(value, "WorkItemsResult");
  return {
    ...(data["anchor_event_seq"] === undefined || data["anchor_event_seq"] === null ? {} : { anchor_event_seq: expectWireInteger(data["anchor_event_seq"], "WorkItemsResult.anchor_event_seq") }),
    ...(data["changed_since_anchor"] === undefined || data["changed_since_anchor"] === null ? {} : { changed_since_anchor: expectWireBoolean(data["changed_since_anchor"], "WorkItemsResult.changed_since_anchor") }),
    items: expectWireArray(requireWireField(data, "items", "WorkItemsResult"), "WorkItemsResult.items"),
    ...(data["next_cursor"] === undefined || data["next_cursor"] === null ? {} : { next_cursor: expectWireString(data["next_cursor"], "WorkItemsResult.next_cursor") }),
    ...(data["total_items"] === undefined || data["total_items"] === null ? {} : { total_items: expectWireInteger(data["total_items"], "WorkItemsResult.total_items") }),
    ...(data["truncated"] === undefined || data["truncated"] === null ? {} : { truncated: expectWireBoolean(data["truncated"], "WorkItemsResult.truncated") }),
  };
}

/** Fail-closed wire parser for WorkEventsResult (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkEventsResult(value: unknown): WorkEventsResult {
  const data = expectWireObject(value, "WorkEventsResult");
  return {
    ...(data["event_high_water_mark"] === undefined || data["event_high_water_mark"] === null ? {} : { event_high_water_mark: expectWireInteger(data["event_high_water_mark"], "WorkEventsResult.event_high_water_mark") }),
    events: expectWireArray(requireWireField(data, "events", "WorkEventsResult"), "WorkEventsResult.events"),
    ...(data["next_after_seq"] === undefined || data["next_after_seq"] === null ? {} : { next_after_seq: expectWireInteger(data["next_after_seq"], "WorkEventsResult.next_after_seq") }),
    ...(data["truncated"] === undefined || data["truncated"] === null ? {} : { truncated: expectWireBoolean(data["truncated"], "WorkEventsResult.truncated") }),
  };
}

/** Fail-closed wire parser for GoalStatusResult (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseGoalStatusResult(value: unknown): GoalStatusResult {
  const data = expectWireObject(value, "GoalStatusResult");
  return {
    attention: parseWorkAttentionBinding(requireWireField(data, "attention", "GoalStatusResult")),
    ...(data["attention_continuity"] === undefined || data["attention_continuity"] === null ? {} : { attention_continuity: parseAttentionContinuityView(data["attention_continuity"]) }),
    ...(data["attention_start_pass"] === undefined || data["attention_start_pass"] === null ? {} : { attention_start_pass: parseAttentionStartPass(data["attention_start_pass"]) }),
    ...(data["attention_turn_starts"] === undefined || data["attention_turn_starts"] === null ? {} : { attention_turn_starts: expectWireString(data["attention_turn_starts"], "GoalStatusResult.attention_turn_starts") }),
    ...(data["attention_weighing"] === undefined || data["attention_weighing"] === null ? {} : { attention_weighing: parseAttentionWeighingView(data["attention_weighing"]) }),
    item: parseWorkItem(requireWireField(data, "item", "GoalStatusResult")),
  };
}

/** Fail-closed wire parser for AttentionListResult (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseAttentionListResult(value: unknown): AttentionListResult {
  const data = expectWireObject(value, "AttentionListResult");
  return {
    attention: expectWireArray(requireWireField(data, "attention", "AttentionListResult"), "AttentionListResult.attention").map((entry) => parseWorkAttentionBinding(entry)),
  };
}

/** Fail-closed wire parser for WorkWaitStatusPage (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkWaitStatusPage(value: unknown): WorkWaitStatusPage {
  const data = expectWireObject(value, "WorkWaitStatusPage");
  return {
    ...(data["truncated"] === undefined || data["truncated"] === null ? {} : { truncated: expectWireBoolean(data["truncated"], "WorkWaitStatusPage.truncated") }),
    waits: expectWireArray(requireWireField(data, "waits", "WorkWaitStatusPage"), "WorkWaitStatusPage.waits").map((entry) => parseWorkWaitStatusRow(entry)),
  };
}

/** Fail-closed wire parser for WorkItemClaim (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkItemClaim(value: unknown): WorkItemClaim {
  const data = expectWireObject(value, "WorkItemClaim");
  return {
    ...(data["claim_revision"] === undefined || data["claim_revision"] === null ? {} : { claim_revision: expectWireInteger(data["claim_revision"], "WorkItemClaim.claim_revision") }),
    claimed_at: expectWireString(requireWireField(data, "claimed_at", "WorkItemClaim"), "WorkItemClaim.claimed_at"),
    ...(data["expiry_observed_at"] === undefined || data["expiry_observed_at"] === null ? {} : { expiry_observed_at: expectWireString(data["expiry_observed_at"], "WorkItemClaim.expiry_observed_at") }),
    ...(data["lease_expires_at"] === undefined || data["lease_expires_at"] === null ? {} : { lease_expires_at: expectWireString(data["lease_expires_at"], "WorkItemClaim.lease_expires_at") }),
    owner: parseWorkItemOwner(requireWireField(data, "owner", "WorkItemClaim")),
  };
}

/** Fail-closed wire parser for WorkCompletionPolicy (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkCompletionPolicy(value: unknown): WorkCompletionPolicy {
  const data = expectWireObject(value, "WorkCompletionPolicy");
  const tag = expectWireString(requireWireField(data, "kind", "WorkCompletionPolicy"), "WorkCompletionPolicy.kind");
  switch (tag) {
    case "self_attest":
      return {
        kind: "self_attest",
      };
    case "host_confirmed":
      return {
        kind: "host_confirmed",
      };
    case "principal_confirmed":
      return {
        kind: "principal_confirmed",
      };
    case "supervisor":
      return {
        kind: "supervisor",
        owner_key: parseWorkOwnerKey(requireWireField(data, "owner_key", "WorkCompletionPolicy")),
      };
    case "reviewer_quorum":
      return {
        kind: "reviewer_quorum",
        threshold: expectWireInteger(requireWireField(data, "threshold", "WorkCompletionPolicy"), "WorkCompletionPolicy.reviewer_quorum.threshold"),
      };
    default:
      throw wireParseError("WorkCompletionPolicy", `unknown \`kind\` value \`${tag}\``);
  }
}

/** Fail-closed wire parser for WorkEvidenceRef (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkEvidenceRef(value: unknown): WorkEvidenceRef {
  const data = expectWireObject(value, "WorkEvidenceRef");
  return {
    ...(data["confirmation_kind"] === undefined || data["confirmation_kind"] === null ? {} : { confirmation_kind: parseWorkEvidenceKind(data["confirmation_kind"]) }),
    ...(data["confirming_owner_key"] === undefined || data["confirming_owner_key"] === null ? {} : { confirming_owner_key: parseWorkOwnerKey(data["confirming_owner_key"]) }),
    ...(data["execution_binding_id"] === undefined || data["execution_binding_id"] === null ? {} : { execution_binding_id: expectWireString(data["execution_binding_id"], "WorkEvidenceRef.execution_binding_id") }),
    id: expectWireString(requireWireField(data, "id", "WorkEvidenceRef"), "WorkEvidenceRef.id"),
    kind: expectWireString(requireWireField(data, "kind", "WorkEvidenceRef"), "WorkEvidenceRef.kind"),
    ...(data["label"] === undefined || data["label"] === null ? {} : { label: expectWireString(data["label"], "WorkEvidenceRef.label") }),
    ...(data["summary"] === undefined || data["summary"] === null ? {} : { summary: expectWireString(data["summary"], "WorkEvidenceRef.summary") }),
    ...(data["withdraws"] === undefined || data["withdraws"] === null ? {} : { withdraws: expectWireArray(data["withdraws"], "WorkEvidenceRef.withdraws").map((entry) => expectWireString(entry, "WorkEvidenceRef.withdraws[]")) }),
  };
}

/** Fail-closed wire parser for WorkItemExternalRef (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkItemExternalRef(value: unknown): WorkItemExternalRef {
  const data = expectWireObject(value, "WorkItemExternalRef");
  return {
    id: expectWireString(requireWireField(data, "id", "WorkItemExternalRef"), "WorkItemExternalRef.id"),
    kind: expectWireString(requireWireField(data, "kind", "WorkItemExternalRef"), "WorkItemExternalRef.kind"),
    ...(data["url"] === undefined || data["url"] === null ? {} : { url: expectWireString(data["url"], "WorkItemExternalRef.url") }),
  };
}

/** Fail-closed wire parser for WorkItemOwner (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkItemOwner(value: unknown): WorkItemOwner {
  const data = expectWireObject(value, "WorkItemOwner");
  return {
    ...(data["display_name"] === undefined || data["display_name"] === null ? {} : { display_name: expectWireString(data["display_name"], "WorkItemOwner.display_name") }),
    key: parseWorkOwnerKey(requireWireField(data, "key", "WorkItemOwner")),
  };
}

/** Fail-closed wire parser for WorkEdgeKind (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkEdgeKind(value: unknown): WorkEdgeKind {
  return expectWireEnum(value, ["blocks", "parent", "related", "supersedes", "derived_from"], "WorkEdgeKind") as WorkEdgeKind;
}

/** Fail-closed wire parser for WorkGraphEventKind (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkGraphEventKind(value: unknown): WorkGraphEventKind {
  return expectWireEnum(value, ["created", "updated", "readiness_observed", "claimed", "released", "blocked", "unblocked", "closed", "linked", "evidence_added", "attention_created", "attention_updated", "execution_bound", "execution_transitioned"], "WorkGraphEventKind") as WorkGraphEventKind;
}

/** Fail-closed wire parser for WorkGraphEventRecord (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkGraphEventRecord(value: unknown): WorkGraphEventRecord {
  const data = expectWireObject(value, "WorkGraphEventRecord");
  return {
    ...(data["actor"] === undefined || data["actor"] === null ? {} : { actor: parseWorkOwnerKey(data["actor"]) }),
    at: expectWireString(requireWireField(data, "at", "WorkGraphEventRecord"), "WorkGraphEventRecord.at"),
    ...(data["facts"] === undefined || data["facts"] === null ? {} : { facts: expectWireArray(data["facts"], "WorkGraphEventRecord.facts") }),
    ...(data["item_id"] === undefined || data["item_id"] === null ? {} : { item_id: expectWireString(data["item_id"], "WorkGraphEventRecord.item_id") }),
    kind: parseWorkGraphEventKind(requireWireField(data, "kind", "WorkGraphEventRecord")),
    namespace: expectWireString(requireWireField(data, "namespace", "WorkGraphEventRecord"), "WorkGraphEventRecord.namespace"),
    ...(data["payload"] === undefined || data["payload"] === null ? {} : { payload: data["payload"] }),
    ...(data["previous_labels"] === undefined || data["previous_labels"] === null ? {} : { previous_labels: expectWireArray(data["previous_labels"], "WorkGraphEventRecord.previous_labels").map((entry) => expectWireString(entry, "WorkGraphEventRecord.previous_labels[]")) }),
    realm_id: expectWireString(requireWireField(data, "realm_id", "WorkGraphEventRecord"), "WorkGraphEventRecord.realm_id"),
    ...(data["seq"] === undefined || data["seq"] === null ? {} : { seq: expectWireInteger(data["seq"], "WorkGraphEventRecord.seq") }),
  };
}

/** Fail-closed wire parser for WorkAttentionBinding (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkAttentionBinding(value: unknown): WorkAttentionBinding {
  const data = expectWireObject(value, "WorkAttentionBinding");
  return {
    binding_id: expectWireString(requireWireField(data, "binding_id", "WorkAttentionBinding"), "WorkAttentionBinding.binding_id"),
    created_at: expectWireString(requireWireField(data, "created_at", "WorkAttentionBinding"), "WorkAttentionBinding.created_at"),
    delegated_authority: parseAttentionDelegatedAuthority(requireWireField(data, "delegated_authority", "WorkAttentionBinding")),
    ...(data["machine_state"] === undefined || data["machine_state"] === null ? {} : { machine_state: expectWireObject(data["machine_state"], "WorkAttentionBinding.machine_state") }),
    mode: parseWorkAttentionMode(requireWireField(data, "mode", "WorkAttentionBinding")),
    ...(data["projection_policy"] === undefined || data["projection_policy"] === null ? {} : { projection_policy: parseAttentionProjectionPolicy(data["projection_policy"]) }),
    status: parseWorkAttentionStatus(requireWireField(data, "status", "WorkAttentionBinding")),
    target: parseWorkAttentionTarget(requireWireField(data, "target", "WorkAttentionBinding")),
    updated_at: expectWireString(requireWireField(data, "updated_at", "WorkAttentionBinding"), "WorkAttentionBinding.updated_at"),
    work_ref: parseWorkItemRef(requireWireField(data, "work_ref", "WorkAttentionBinding")),
  };
}

/** Wire parser for AttentionContinuityView (K21): a variant this SDK knows is parsed fail-closed (MeerkatError(INVALID_RESPONSE)); an object whose `continuity` it does not know is kept as it came. */
export function parseAttentionContinuityView(value: unknown): AttentionContinuityView {
  const data = expectWireObject(value, "AttentionContinuityView");
  const tag = expectWireString(requireWireField(data, "continuity", "AttentionContinuityView"), "AttentionContinuityView.continuity");
  switch (tag) {
    case "no_head":
      return {
        continuity: "no_head",
      };
    case "read":
      return {
        continuity: "read",
        enrolled: expectWireBoolean(requireWireField(data, "enrolled", "AttentionContinuityView"), "AttentionContinuityView.read.enrolled"),
        ledger_epoch: expectWireInteger(requireWireField(data, "ledger_epoch", "AttentionContinuityView"), "AttentionContinuityView.read.ledger_epoch"),
        ledger_resolutions: expectWireInteger(requireWireField(data, "ledger_resolutions", "AttentionContinuityView"), "AttentionContinuityView.read.ledger_resolutions"),
        ledger_starts: expectWireInteger(requireWireField(data, "ledger_starts", "AttentionContinuityView"), "AttentionContinuityView.read.ledger_starts"),
        verdict: expectWireString(requireWireField(data, "verdict", "AttentionContinuityView"), "AttentionContinuityView.read.verdict"),
        witness: parseAttentionWitnessView(requireWireField(data, "witness", "AttentionContinuityView")),
      };
    case "unanswered":
      return {
        continuity: "unanswered",
      };
    default:
      // A `continuity` this SDK does not know: kept as it came.
      return data as unknown as AttentionContinuityView;
  }
}

/** Wire parser for AttentionStartPass (K21): a variant this SDK knows is parsed fail-closed (MeerkatError(INVALID_RESPONSE)); an object whose `pass` it does not know is kept as it came. */
export function parseAttentionStartPass(value: unknown): AttentionStartPass {
  const data = expectWireObject(value, "AttentionStartPass");
  const tag = expectWireString(requireWireField(data, "pass", "AttentionStartPass"), "AttentionStartPass.pass");
  switch (tag) {
    case "not_run":
      return {
        pass: "not_run",
        reason: expectWireString(requireWireField(data, "reason", "AttentionStartPass"), "AttentionStartPass.not_run.reason"),
      };
    case "in_progress":
      return {
        pass: "in_progress",
        pass_id: expectWireString(requireWireField(data, "pass_id", "AttentionStartPass"), "AttentionStartPass.in_progress.pass_id"),
        started_at: expectWireString(requireWireField(data, "started_at", "AttentionStartPass"), "AttentionStartPass.in_progress.started_at"),
      };
    case "complete":
      return {
        pass: "complete",
        decision: parseAttentionStartPassDecision(requireWireField(data, "decision", "AttentionStartPass")),
        ended_at: expectWireString(requireWireField(data, "ended_at", "AttentionStartPass"), "AttentionStartPass.complete.ended_at"),
        pass_id: expectWireString(requireWireField(data, "pass_id", "AttentionStartPass"), "AttentionStartPass.complete.pass_id"),
        started_at: expectWireString(requireWireField(data, "started_at", "AttentionStartPass"), "AttentionStartPass.complete.started_at"),
      };
    case "unanswered":
      return {
        pass: "unanswered",
      };
    default:
      // A `pass` this SDK does not know: kept as it came.
      return data as unknown as AttentionStartPass;
  }
}

/** Wire parser for AttentionWeighingView (K21): a variant this SDK knows is parsed fail-closed (MeerkatError(INVALID_RESPONSE)); an object whose `ledger` it does not know is kept as it came. */
export function parseAttentionWeighingView(value: unknown): AttentionWeighingView {
  const data = expectWireObject(value, "AttentionWeighingView");
  const tag = expectWireString(requireWireField(data, "ledger", "AttentionWeighingView"), "AttentionWeighingView.ledger");
  switch (tag) {
    case "no_ledger":
      return {
        ledger: "no_ledger",
      };
    case "unknown_ledger_version":
      return {
        ledger: "unknown_ledger_version",
        version: expectWireInteger(requireWireField(data, "version", "AttentionWeighingView"), "AttentionWeighingView.unknown_ledger_version.version"),
      };
    case "earlier_ledger_version":
      return {
        ledger: "earlier_ledger_version",
        version: expectWireInteger(requireWireField(data, "version", "AttentionWeighingView"), "AttentionWeighingView.earlier_ledger_version.version"),
      };
    case "unreadable_ledger":
      return {
        ledger: "unreadable_ledger",
      };
    case "no_row":
      return {
        ledger: "no_row",
      };
    case "unreadable_row":
      return {
        ledger: "unreadable_row",
      };
    case "row":
      return {
        ledger: "row",
        evidence: expectWireString(requireWireField(data, "evidence", "AttentionWeighingView"), "AttentionWeighingView.row.evidence"),
        incomplete_end_starts: expectWireInteger(requireWireField(data, "incomplete_end_starts", "AttentionWeighingView"), "AttentionWeighingView.row.incomplete_end_starts"),
        item_revision: expectWireInteger(requireWireField(data, "item_revision", "AttentionWeighingView"), "AttentionWeighingView.row.item_revision"),
        marked_by: parseAttentionMarkedByView(requireWireField(data, "marked_by", "AttentionWeighingView")),
        marked_item_revision: expectWireInteger(requireWireField(data, "marked_item_revision", "AttentionWeighingView"), "AttentionWeighingView.row.marked_item_revision"),
        reconciliations: expectWireArray(requireWireField(data, "reconciliations", "AttentionWeighingView"), "AttentionWeighingView.row.reconciliations").map((entry) => parseAttentionReconciliationView(entry)),
        record: expectWireString(requireWireField(data, "record", "AttentionWeighingView"), "AttentionWeighingView.row.record"),
        row_revision: expectWireInteger(requireWireField(data, "row_revision", "AttentionWeighingView"), "AttentionWeighingView.row.row_revision"),
        started_claimed_at_utc_ms: expectWireInteger(requireWireField(data, "started_claimed_at_utc_ms", "AttentionWeighingView"), "AttentionWeighingView.row.started_claimed_at_utc_ms"),
        started_over_item_revision: expectWireInteger(requireWireField(data, "started_over_item_revision", "AttentionWeighingView"), "AttentionWeighingView.row.started_over_item_revision"),
        started_over_record: expectWireString(requireWireField(data, "started_over_record", "AttentionWeighingView"), "AttentionWeighingView.row.started_over_record"),
        starts: expectWireInteger(requireWireField(data, "starts", "AttentionWeighingView"), "AttentionWeighingView.row.starts"),
        verdict: expectWireString(requireWireField(data, "verdict", "AttentionWeighingView"), "AttentionWeighingView.row.verdict"),
      };
    case "unanswered":
      return {
        ledger: "unanswered",
      };
    default:
      // A `ledger` this SDK does not know: kept as it came.
      return data as unknown as AttentionWeighingView;
  }
}

/** Fail-closed wire parser for WorkWaitStatusRow (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkWaitStatusRow(value: unknown): WorkWaitStatusRow {
  const data = expectWireObject(value, "WorkWaitStatusRow");
  return {
    created_at: expectWireString(requireWireField(data, "created_at", "WorkWaitStatusRow"), "WorkWaitStatusRow.created_at"),
    deadline_at: expectWireString(requireWireField(data, "deadline_at", "WorkWaitStatusRow"), "WorkWaitStatusRow.deadline_at"),
    ...(data["ended_at"] === undefined || data["ended_at"] === null ? {} : { ended_at: expectWireString(data["ended_at"], "WorkWaitStatusRow.ended_at") }),
    ...(data["ended_by"] === undefined || data["ended_by"] === null ? {} : { ended_by: parseWorkWaitEndedBy(data["ended_by"]) }),
    ...(data["evidence_count_at_open"] === undefined || data["evidence_count_at_open"] === null ? {} : { evidence_count_at_open: expectWireInteger(data["evidence_count_at_open"], "WorkWaitStatusRow.evidence_count_at_open") }),
    item_id: expectWireString(requireWireField(data, "item_id", "WorkWaitStatusRow"), "WorkWaitStatusRow.item_id"),
    ...(data["on"] === undefined || data["on"] === null ? {} : { on: parseWorkWaitOn(data["on"]) }),
    owner_wake: parseWorkWaitWakeState(requireWireField(data, "owner_wake", "WorkWaitStatusRow")),
    state: parseWorkWaitState(requireWireField(data, "state", "WorkWaitStatusRow")),
    until: parseWorkWaitCondition(requireWireField(data, "until", "WorkWaitStatusRow")),
    wait_id: expectWireString(requireWireField(data, "wait_id", "WorkWaitStatusRow"), "WorkWaitStatusRow.wait_id"),
    waiter_wake: parseWorkWaitWakeState(requireWireField(data, "waiter_wake", "WorkWaitStatusRow")),
  };
}

/** Fail-closed wire parser for WorkOwnerKey (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkOwnerKey(value: unknown): WorkOwnerKey {
  const data = expectWireObject(value, "WorkOwnerKey");
  return {
    id: expectWireString(requireWireField(data, "id", "WorkOwnerKey"), "WorkOwnerKey.id"),
    kind: parseWorkOwnerKind(requireWireField(data, "kind", "WorkOwnerKey")),
  };
}

/** Fail-closed wire parser for WorkEvidenceKind (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkEvidenceKind(value: unknown): WorkEvidenceKind {
  return expectWireEnum(value, ["host_confirmation", "principal_confirmation", "supervisor_confirmation", "reviewer_confirmation", "self_attest"], "WorkEvidenceKind") as WorkEvidenceKind;
}

/** Fail-closed wire parser for AttentionDelegatedAuthority (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseAttentionDelegatedAuthority(value: unknown): AttentionDelegatedAuthority {
  return expectWireEnum(value, ["add_evidence", "close_own_review_item", "request_closure", "close_if_policy_allows"], "AttentionDelegatedAuthority") as AttentionDelegatedAuthority;
}

/** Fail-closed wire parser for WorkAttentionMode (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkAttentionMode(value: unknown): WorkAttentionMode {
  return expectWireEnum(value, ["pursue", "coordinate", "review", "falsify", "judge", "observe"], "WorkAttentionMode") as WorkAttentionMode;
}

/** Fail-closed wire parser for AttentionProjectionPolicy (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseAttentionProjectionPolicy(value: unknown): AttentionProjectionPolicy {
  const data = expectWireObject(value, "AttentionProjectionPolicy");
  return {
    ...(data["include_parent_context"] === undefined || data["include_parent_context"] === null ? {} : { include_parent_context: expectWireBoolean(data["include_parent_context"], "AttentionProjectionPolicy.include_parent_context") }),
    ...(data["max_text_chars"] === undefined || data["max_text_chars"] === null ? {} : { max_text_chars: expectWireInteger(data["max_text_chars"], "AttentionProjectionPolicy.max_text_chars") }),
  };
}

/** Fail-closed wire parser for WorkAttentionStatus (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkAttentionStatus(value: unknown): WorkAttentionStatus {
  const data = expectWireObject(value, "WorkAttentionStatus");
  const tag = expectWireString(requireWireField(data, "state", "WorkAttentionStatus"), "WorkAttentionStatus.state");
  switch (tag) {
    case "active":
      return {
        state: "active",
      };
    case "paused":
      return {
        state: "paused",
        ...(data["until"] === undefined || data["until"] === null ? {} : { until: expectWireString(data["until"], "WorkAttentionStatus.paused.until") }),
      };
    case "superseded":
      return {
        state: "superseded",
      };
    case "stopped":
      return {
        state: "stopped",
      };
    default:
      throw wireParseError("WorkAttentionStatus", `unknown \`state\` value \`${tag}\``);
  }
}

/** Fail-closed wire parser for WorkAttentionTarget (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkAttentionTarget(value: unknown): WorkAttentionTarget {
  const data = expectWireObject(value, "WorkAttentionTarget");
  const tag = expectWireString(requireWireField(data, "kind", "WorkAttentionTarget"), "WorkAttentionTarget.kind");
  switch (tag) {
    case "session":
      return {
        kind: "session",
        session_id: expectWireString(requireWireField(data, "session_id", "WorkAttentionTarget"), "WorkAttentionTarget.session.session_id"),
      };
    case "lowered_owner":
      return {
        kind: "lowered_owner",
        owner_key: parseWorkOwnerKey(requireWireField(data, "owner_key", "WorkAttentionTarget")),
      };
    default:
      throw wireParseError("WorkAttentionTarget", `unknown \`kind\` value \`${tag}\``);
  }
}

/** Fail-closed wire parser for WorkItemRef (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkItemRef(value: unknown): WorkItemRef {
  const data = expectWireObject(value, "WorkItemRef");
  return {
    item_id: expectWireString(requireWireField(data, "item_id", "WorkItemRef"), "WorkItemRef.item_id"),
    namespace: expectWireString(requireWireField(data, "namespace", "WorkItemRef"), "WorkItemRef.namespace"),
    realm_id: expectWireString(requireWireField(data, "realm_id", "WorkItemRef"), "WorkItemRef.realm_id"),
  };
}

/** Wire parser for AttentionWitnessView (K21): a variant this SDK knows is parsed fail-closed (MeerkatError(INVALID_RESPONSE)); an object whose `witness` it does not know is kept as it came. */
export function parseAttentionWitnessView(value: unknown): AttentionWitnessView {
  const data = expectWireObject(value, "AttentionWitnessView");
  const tag = expectWireString(requireWireField(data, "witness", "AttentionWitnessView"), "AttentionWitnessView.witness");
  switch (tag) {
    case "not_held":
      return {
        witness: "not_held",
      };
    case "held":
      return {
        witness: "held",
        epoch: expectWireInteger(requireWireField(data, "epoch", "AttentionWitnessView"), "AttentionWitnessView.held.epoch"),
        names_ledger: expectWireBoolean(requireWireField(data, "names_ledger", "AttentionWitnessView"), "AttentionWitnessView.held.names_ledger"),
        resolutions: expectWireInteger(requireWireField(data, "resolutions", "AttentionWitnessView"), "AttentionWitnessView.held.resolutions"),
        starts: expectWireInteger(requireWireField(data, "starts", "AttentionWitnessView"), "AttentionWitnessView.held.starts"),
      };
    default:
      // A `witness` this SDK does not know: kept as it came.
      return data as unknown as AttentionWitnessView;
  }
}

/** Wire parser for AttentionStartPassDecision (K21): a variant this SDK knows is parsed fail-closed (MeerkatError(INVALID_RESPONSE)); an object whose `kind` it does not know is kept as it came. */
export function parseAttentionStartPassDecision(value: unknown): AttentionStartPassDecision {
  const data = expectWireObject(value, "AttentionStartPassDecision");
  const tag = expectWireString(requireWireField(data, "kind", "AttentionStartPassDecision"), "AttentionStartPassDecision.kind");
  switch (tag) {
    case "not_asked":
      return {
        kind: "not_asked",
      };
    case "opted_out":
      return {
        kind: "opted_out",
      };
    case "handed_over":
      return {
        kind: "handed_over",
        starts: expectWireInteger(requireWireField(data, "starts", "AttentionStartPassDecision"), "AttentionStartPassDecision.handed_over.starts"),
      };
    case "hand_over_refused":
      return {
        kind: "hand_over_refused",
        starts: expectWireInteger(requireWireField(data, "starts", "AttentionStartPassDecision"), "AttentionStartPassDecision.hand_over_refused.starts"),
        withdrawn: expectWireBoolean(requireWireField(data, "withdrawn", "AttentionStartPassDecision"), "AttentionStartPassDecision.hand_over_refused.withdrawn"),
      };
    case "hand_over_failed":
      return {
        kind: "hand_over_failed",
        starts: expectWireInteger(requireWireField(data, "starts", "AttentionStartPassDecision"), "AttentionStartPassDecision.hand_over_failed.starts"),
      };
    case "up_to_date":
      return {
        kind: "up_to_date",
      };
    case "already_started":
      return {
        kind: "already_started",
        ...(data["starts"] === undefined || data["starts"] === null ? {} : { starts: expectWireInteger(data["starts"], "AttentionStartPassDecision.already_started.starts") }),
      };
    case "claim_lost":
      return {
        kind: "claim_lost",
      };
    case "not_active":
      return {
        kind: "not_active",
      };
    case "no_record":
      return {
        kind: "no_record",
      };
    case "untrusted":
      return {
        kind: "untrusted",
      };
    case "unresolved":
      return {
        kind: "unresolved",
      };
    case "ended_incomplete":
      return {
        kind: "ended_incomplete",
      };
    case "offer_refused":
      return {
        kind: "offer_refused",
      };
    case "exchange_limit":
      return {
        kind: "exchange_limit",
        limit: expectWireInteger(requireWireField(data, "limit", "AttentionStartPassDecision"), "AttentionStartPassDecision.exchange_limit.limit"),
        starts: expectWireInteger(requireWireField(data, "starts", "AttentionStartPassDecision"), "AttentionStartPassDecision.exchange_limit.starts"),
      };
    case "continuity_not_carried":
      return {
        kind: "continuity_not_carried",
      };
    case "store_written_past_the_ledger":
      return {
        kind: "store_written_past_the_ledger",
      };
    case "no_ledger":
      return {
        kind: "no_ledger",
      };
    case "unknown_ledger_version":
      return {
        kind: "unknown_ledger_version",
        version: expectWireInteger(requireWireField(data, "version", "AttentionStartPassDecision"), "AttentionStartPassDecision.unknown_ledger_version.version"),
      };
    case "unreadable_row":
      return {
        kind: "unreadable_row",
      };
    case "stale_row":
      return {
        kind: "stale_row",
      };
    case "continuity_witness_failed":
      return {
        kind: "continuity_witness_failed",
      };
    case "witness_not_held":
      return {
        kind: "witness_not_held",
      };
    case "commit_not_known":
      return {
        kind: "commit_not_known",
      };
    case "store_error":
      return {
        kind: "store_error",
      };
    default:
      // A `kind` this SDK does not know: kept as it came.
      return data as unknown as AttentionStartPassDecision;
  }
}

/** Wire parser for AttentionMarkedByView (K21): a variant this SDK knows is parsed fail-closed (MeerkatError(INVALID_RESPONSE)); an object whose `writer` it does not know is kept as it came. */
export function parseAttentionMarkedByView(value: unknown): AttentionMarkedByView {
  const data = expectWireObject(value, "AttentionMarkedByView");
  const tag = expectWireString(requireWireField(data, "writer", "AttentionMarkedByView"), "AttentionMarkedByView.writer");
  switch (tag) {
    case "not_marked":
      return {
        writer: "not_marked",
      };
    case "member":
      return {
        writer: "member",
        owner: parseWorkOwnerKey(requireWireField(data, "owner", "AttentionMarkedByView")),
      };
    case "host_operator":
      return {
        writer: "host_operator",
        principal: expectWireString(requireWireField(data, "principal", "AttentionMarkedByView"), "AttentionMarkedByView.host_operator.principal"),
      };
    default:
      // A `writer` this SDK does not know: kept as it came.
      return data as unknown as AttentionMarkedByView;
  }
}

/** Fail-closed wire parser for AttentionReconciliationView (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseAttentionReconciliationView(value: unknown): AttentionReconciliationView {
  const data = expectWireObject(value, "AttentionReconciliationView");
  return {
    acknowledged_incomplete_end_starts: expectWireInteger(requireWireField(data, "acknowledged_incomplete_end_starts", "AttentionReconciliationView"), "AttentionReconciliationView.acknowledged_incomplete_end_starts"),
    at: expectWireString(requireWireField(data, "at", "AttentionReconciliationView"), "AttentionReconciliationView.at"),
    item_revision: expectWireInteger(requireWireField(data, "item_revision", "AttentionReconciliationView"), "AttentionReconciliationView.item_revision"),
    kept_marked_item_revision: expectWireInteger(requireWireField(data, "kept_marked_item_revision", "AttentionReconciliationView"), "AttentionReconciliationView.kept_marked_item_revision"),
    principal: expectWireString(requireWireField(data, "principal", "AttentionReconciliationView"), "AttentionReconciliationView.principal"),
    reason: expectWireString(requireWireField(data, "reason", "AttentionReconciliationView"), "AttentionReconciliationView.reason"),
    reconciled_from: expectWireString(requireWireField(data, "reconciled_from", "AttentionReconciliationView"), "AttentionReconciliationView.reconciled_from"),
    starts: expectWireInteger(requireWireField(data, "starts", "AttentionReconciliationView"), "AttentionReconciliationView.starts"),
  };
}

/** Wire parser for WorkWaitEndedBy, a status word: a word this version does not know is kept as it is; a value that is no string throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkWaitEndedBy(value: unknown): WorkWaitEndedBy {
  return expectWireString(value, "WorkWaitEndedBy");
}

/** Wire parser for WorkWaitOn, a status word: a word this version does not know is kept as it is; a value that is no string throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkWaitOn(value: unknown): WorkWaitOn {
  return expectWireString(value, "WorkWaitOn");
}

/** Wire parser for WorkWaitWakeState, a status word: a word this version does not know is kept as it is; a value that is no string throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkWaitWakeState(value: unknown): WorkWaitWakeState {
  return expectWireString(value, "WorkWaitWakeState");
}

/** Wire parser for WorkWaitState, a status word: a word this version does not know is kept as it is; a value that is no string throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkWaitState(value: unknown): WorkWaitState {
  return expectWireString(value, "WorkWaitState");
}

/** Wire parser for WorkWaitCondition, a status word: a word this version does not know is kept as it is; a value that is no string throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkWaitCondition(value: unknown): WorkWaitCondition {
  return expectWireString(value, "WorkWaitCondition");
}

/** Fail-closed wire parser for WorkOwnerKind (K21): throws MeerkatError(INVALID_RESPONSE). */
export function parseWorkOwnerKind(value: unknown): WorkOwnerKind {
  return expectWireEnum(value, ["principal", "agent", "session", "mob", "label"], "WorkOwnerKind") as WorkOwnerKind;
}
