//! Operator verbs for oversized/wedged member transcripts.
//!
//! Two verbs, one incident class (a member transcript
//! grows past what a turn can carry and the only prior remedy was row
//! surgery):
//!
//! - `meta/compact_member` — the routine verb. Arms a temporary
//!   auto-compaction floor for the identity (bridge-applied via the typed
//!   `override_profile.auto_compact_threshold` carrier), rebuilds the member
//!   onto its SAME durable session (a retire, then a fresh embodiment, under
//!   one lifecycle lock) so a fresh build picks the floor up, drives one
//!   queued maintenance turn so the forced compaction fires at that turn's
//!   pre-LLM boundary, then disarms the floor and rebuilds again so the live
//!   build returns to the original profile value. A maintenance turn that
//!   ends for good without completing (abandoned, cancelled) gets the same
//!   restoring rebuild before its failure is answered; only an outcome
//!   that does not prove the turn ended leaves the floor in place. A floor
//!   left in place keeps the member compacting at it (one attempt per
//!   compaction cadence), across restarts too: the session-level override
//!   is not durable across recovery, but Core journals the seat's profile
//!   override, which re-supplies the floor on every build.
//!
//! - `meta/bound_member_transcript` — the surgical escape hatch. Commits
//!   one audited keep-last-N rewrite through meerkat's
//!   `SessionServiceTranscriptEditExt` on the CONCRETE persistent session
//!   service (the erased `dyn MobSessionService` cannot reach the extension
//!   trait — no trait upcasting), with a pair-safe cut point that never
//!   separates an assistant tool-use message from its adjacent tool_results.
//!   The service refuses live/running sessions with `SessionError::Busy`
//!   (`TranscriptEditRunningBehavior` has only `Reject`); that surfaces as
//!   this verb's typed refusal — quiesce the member first (retire/park), then
//!   retry. The cut knowingly drops EVERYTHING before it, the system prompt
//!   and any detached `fork_off`/council completion entries included; the
//!   response reports how many completion entries went
//!   (`dropped_completion_entries`) so that loss is never silent.
//!
//! - `meta/prune_member_system_rows`: the precise remedy for stale
//!   ordinary System rows (prompts earlier boots re-authored): it removes
//!   the rows the host names (each by its 0-based index and the
//!   `sha256:<hex>` digest of its content, as a member history read showed
//!   it) in one audited rewrite through meerkat's
//!   `SessionServiceTranscriptEditExt::prune_system_rows`, on the same
//!   concrete session service. Nothing else moves; with
//!   `retire_superseded_activation_bodies` the same commit retires the
//!   bodies of superseded instruction activations. A dormant member is not
//!   woken and no model is called; a running one answers the same typed
//!   busy refusal, and a refused row answers `-32602` with the row's index
//!   and typed cause, nothing written.
//!
//! These verbs resolve their target through the same identity-control gate
//! the neighboring destructive verbs (`meta/respawn`, `meta/reset`,
//! `meta/retire`) use, so identities the gateway does not own are refused
//! at resolution.
//!
//! A third pair, the member's standing instructions (a restored member
//! otherwise keeps running the prompt minted with its session after its
//! skills changed, because resume authors nothing):
//!
//! - `meta/member_activate_instruction` appends one keyed, immutable
//!   instruction activation to the member's CURRENT session through Meerkat's
//!   member-level door, `MobHandle::activate_member_instruction`. It holds the
//!   session's runtime turn-finalization boundary and applies the shared
//!   runtime admission. History is never rewritten: the activation is a new
//!   transcript row, and re-applying the effective activation is a typed
//!   `duplicate`. A call made mid-turn BLOCKS until that turn finalizes (it
//!   can wait for a whole turn) and applies at the boundary, never inside the
//!   turn. If work is still queued at the boundary, or there is no session or
//!   an open live channel, the refusal goes back to the host as a typed
//!   admission class. No read deadline wraps this mutation, and nothing
//!   retries here.
//! - `meta/member_instruction_activations` reads the durable activation
//!   records of the member's current session.
//!
//! And the gateway mob's operator instructions: standing System-plane
//! instructions by slot and revision, the desired set Meerkat's mob keeps
//! and delivers at each member's next run start (the activation verbs above
//! are deprecated in their favour):
//!
//! - `meta/set_instruction` writes one for every member, the members of one
//!   profile or one identity (`MobHandle::set_operator_instruction`);
//! - `meta/revoke_instruction` revokes one at a higher revision;
//! - `meta/instruction_status` reads the records and one page of members,
//!   each named by its Meta identity.
//!
//! They map Meta's names onto the mob and keep no state of their own.
//!
//! All of these are host verbs: they exist only on the gateway's host
//! JSON-RPC surface and its SDKs, never in an agent tool catalog.

use super::*;
use crate::identity_first::AgentIdentity;
use meerkat_core::SessionError;
use meerkat_core::types::{Message, SystemNoticeKind, SystemNoticeMessage};
use std::num::NonZeroU64;

/// Typed refusal: the target session is live/running and transcript surgery
/// only supports `Reject` while work is active. Distinct from the SDKs'
/// reserved `-32004` capability code and the identity-plane `-32001..-32005`
/// band.
pub const OPERATOR_SESSION_BUSY_CODE: i64 = -32015;

/// The verb exists on this gateway build but its wiring is absent (no
/// compaction-floor registry / no concrete transcript-edit service threaded
/// into the RPC context).
pub const OPERATOR_VERB_UNAVAILABLE_CODE: i64 = -32016;

/// Default temporary floor: small enough that any oversized transcript is
/// past it, large enough to be a legal non-zero threshold.
const DEFAULT_COMPACT_FLOOR_TOKENS: u64 = 1024;

/// Default budget for the forced-compaction maintenance turn.
const DEFAULT_COMPACT_TIMEOUT_MS: u64 = 60_000;

/// Secondary observation budget after the caller's deadline. Expiry reports
/// pending ownership; it does not cancel the exact-input observer or its cleanup.
const COMPACT_TIMEOUT_EVIDENCE_BUDGET: Duration = Duration::from_secs(5);

/// Default keep-last-N for `bound_member_transcript`.
const DEFAULT_BOUND_KEEP_LAST: usize = 50;

fn rpc_error(response_id: Value, code: i64, message: String) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message,
            data: None,
        }),
    }
}

fn rpc_result(response_id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: Some(result),
        error: None,
    }
}

fn optional_u64_param(params: &Value, field: &str) -> Result<Option<u64>, String> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(parsed) if parsed > 0 => Ok(Some(parsed)),
            _ => Err(format!("{field} must be a positive integer")),
        },
    }
}

/// The largest prefix length that can be cut while keeping at least
/// `keep_last` trailing messages without orphaning a tool pair.
///
/// The transcript shape rule (meerkat-core `validate_transcript_tool_result_shape`)
/// makes tool pairs ADJACENT: every `ToolResults` is immediately preceded by
/// the assistant tool-use message carrying exactly its tool_use_id set, and
/// vice versa. A cut point is therefore pair-safe iff the first KEPT message
/// is not a `ToolResults`; walking the cut back one message re-includes the
/// paired assistant message. In a shape-valid transcript one step suffices
/// (two adjacent `ToolResults` are impossible); the loop is defensive.
pub(crate) fn pair_safe_cut_index(messages: &[Message], keep_last: usize) -> usize {
    let mut cut = messages.len().saturating_sub(keep_last);
    while cut > 0 && matches!(messages.get(cut), Some(Message::ToolResults { .. })) {
        cut -= 1;
    }
    cut
}

/// How many detached job completion entries lie before `cut`, the rows a
/// keep-last-N bound drops. Recognized by the typed completion marker only.
pub(crate) fn completion_entries_before_cut(messages: &[Message], cut: usize) -> usize {
    messages
        .iter()
        .take(cut)
        .filter(|message| crate::detached_completion::is_detached_completion_entry(message))
        .count()
}

struct ResolvedOperatorTarget {
    identity: AgentIdentity,
    /// Alias-pinned lifecycle precondition, mirroring `meta/respawn`:
    /// present only when the caller addressed the member by its reserved
    /// generated runtime alias.
    expected_alias: Option<String>,
}

/// Shared target resolution + authorization for both operator verbs: the
/// exact identity-control gate the destructive identity verbs use, including
/// the stale-live-alias refusal.
async fn resolve_operator_target(
    mob: &MobEntryRef<'_>,
    identity_rt: &crate::identity_first::IdentityRuntime,
    params: &Value,
    response_id: &Value,
) -> Result<ResolvedOperatorTarget, Box<JsonRpcResponse>> {
    let identity_str = params
        .get("identity")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    resolve_operator_identity(mob, identity_rt, identity_str, response_id).await
}

/// [`resolve_operator_target`] for an identity a verb carries somewhere
/// other than its top-level `identity` param (an operator instruction's
/// member target).
async fn resolve_operator_identity(
    mob: &MobEntryRef<'_>,
    identity_rt: &crate::identity_first::IdentityRuntime,
    identity_str: &str,
    response_id: &Value,
) -> Result<ResolvedOperatorTarget, Box<JsonRpcResponse>> {
    let target = match resolve_rpc_identity_control_target(mob, identity_rt, identity_str).await {
        Ok(target) => target,
        Err(error) => return Err(Box::new(error.into_response(response_id.clone()))),
    };
    if let Some(response) =
        rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
    {
        return Err(Box::new(response));
    }
    let expected_alias = crate::member_comms_id::is_reserved_generated_alias(identity_str)
        .then(|| identity_str.to_string());
    Ok(ResolvedOperatorTarget {
        identity: target.identity,
        expected_alias,
    })
}

/// Transcript facts read through the concrete session service: message count
/// plus the head revision and the most recent rewrite commit reason.
async fn read_transcript_facts(
    service: &Arc<dyn crate::memory::hygienist::TranscriptEditSessionService>,
    session_id: &meerkat_core::types::SessionId,
) -> Result<(usize, Option<String>, Option<String>), SessionError> {
    let page = service
        .read_history(
            session_id,
            meerkat_core::service::SessionHistoryQuery {
                offset: 0,
                limit: None,
            },
        )
        .await?;
    let (head_revision, last_reason) = match service
        .list_transcript_revisions(
            session_id,
            meerkat_core::service::SessionTranscriptRevisionListQuery {
                limit: None,
                offset: None,
            },
        )
        .await
    {
        Ok(list) => (
            Some(list.head_revision),
            list.entries.last().map(|entry| entry.reason.clone()),
        ),
        Err(SessionError::Unsupported(_)) => (None, None),
        Err(err) => return Err(err),
    };
    Ok((page.messages.len(), head_revision, last_reason))
}

/// JSON-RPC code for a member instruction activation refused at its safe
/// boundary (runtime work still queued, open live channel, no materialized
/// session, a fenced store asking for backoff). The host retries at its own
/// next boundary.
pub const MEMBER_INSTRUCTION_REFUSED_CODE: i64 = OPERATOR_SESSION_BUSY_CODE;

/// The audit actor for host-invoked instruction activations.
const INSTRUCTION_ACTIVATION_ACTOR: &str = "host";

/// Typed JSON-RPC error for a `MemberInstructionActivationError`. The four
/// classes stay distinct in `data.class`; an admission refusal also carries
/// Meerkat's stable `instruction_activation_code`, and a session refusal the
/// session error's stable code plus, when the owner refused the request
/// itself, its typed `InstructionActivationErrorCode`. No class is retried
/// here.
fn member_instruction_error_response(
    response_id: Value,
    error: meerkat_mob::MemberInstructionActivationError,
) -> JsonRpcResponse {
    use meerkat_core::InstructionActivationAdmissionErrorCode as Code;
    use meerkat_core::InstructionActivationErrorCode as RefusalCode;
    use meerkat_mob::MemberInstructionActivationError as Error;
    #[derive(serde::Deserialize)]
    struct ActivationRefusal {
        instruction_activation_code: RefusalCode,
    }
    let message = error.to_string();
    let (code, data) = match &error {
        Error::Admission { code, .. } => {
            let rpc_code = match code {
                Code::UnsupportedCurrentLowering => -32602,
                Code::DurabilityUnavailable => -32603,
                Code::TargetNotMaterialized
                | Code::LiveChannelOpen
                | Code::SessionBusy
                | Code::ExternalWriteFenceConflict
                | Code::ExternalWriteFenceBackoff => MEMBER_INSTRUCTION_REFUSED_CODE,
            };
            (
                rpc_code,
                serde_json::json!({
                    "class": "admission",
                    "instruction_activation_code": code,
                }),
            )
        }
        Error::Session(session_error) => {
            // The session owner reports a refused request as
            // `FailedWithData` carrying its typed `InstructionActivationErrorCode`;
            // that payload is deserialized, never read out of the message.
            let activation_code = match session_error {
                SessionError::FailedWithData { data, .. } => {
                    serde_json::from_value::<ActivationRefusal>(data.clone())
                        .ok()
                        .map(|refusal| refusal.instruction_activation_code)
                }
                _ => None,
            };
            let rpc_code = match (session_error, activation_code) {
                (SessionError::Busy { .. }, _) => MEMBER_INSTRUCTION_REFUSED_CODE,
                (_, Some(RefusalCode::MalformedActivationHistory) | None) => -32603,
                // The request itself is wrong for the member's current
                // activation state: the host fixes it, nothing retries.
                (_, Some(_)) => -32602,
            };
            let mut data = serde_json::json!({
                "class": "session",
                "session_error_code": session_error.code(),
            });
            if let Some(activation_code) = activation_code {
                data["instruction_activation_error_code"] = serde_json::json!(activation_code);
            }
            (rpc_code, data)
        }
        Error::Runtime(_) => (-32603, serde_json::json!({ "class": "runtime" })),
        Error::OwnerTask(_) => (-32603, serde_json::json!({ "class": "owner_task" })),
        // `#[non_exhaustive]`: a class this build does not know is still a
        // typed failure, never a success.
        _ => (-32603, serde_json::json!({ "class": "unknown" })),
    };
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message,
            data: Some(data),
        }),
    }
}

/// `meta/member_activate_instruction`: append one keyed instruction
/// activation to the member's current session at a safe boundary.
///
/// Params: `identity` (the member, resolved through the operator gate) and
/// `activation`, Meerkat's `InstructionActivationRequest` verbatim. The result
/// is `{identity, receipt}` with Meerkat's `InstructionActivationReceipt`
/// (`disposition` is `applied` or `duplicate`).
pub(super) async fn handle_member_activate_instruction(
    mob: &MobEntryRef<'_>,
    ctx: &IdentityFirstContext,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let activation: meerkat_core::InstructionActivationRequest =
        match params.get("activation").cloned() {
            Some(value) => match serde_json::from_value(value) {
                Ok(activation) => activation,
                Err(error) => {
                    return rpc_error(response_id, -32602, format!("invalid activation: {error}"));
                }
            },
            None => {
                return rpc_error(response_id, -32602, "activation is required".to_string());
            }
        };
    let target =
        match resolve_operator_target(mob, ctx.runtime.runtime(), params, &response_id).await {
            Ok(target) => target,
            Err(response) => return *response,
        };
    let member = crate::member_comms_id::mob_member_id(target.identity.as_str());
    let namespace = activation.revision.namespace.clone();
    let key = activation.revision.key.clone();
    let activation_id = activation.activation_id.clone();
    match mob
        .mob_handle()
        .activate_member_instruction(&member, activation)
        .await
    {
        Ok(receipt) => {
            tracing::info!(
                actor = INSTRUCTION_ACTIVATION_ACTOR,
                identity = %target.identity,
                namespace = %namespace,
                key = %key,
                activation_id = %activation_id,
                disposition = ?receipt.disposition,
                session_id = %receipt.record.session_id,
                transcript_revision = %receipt.record.projection_witness.transcript_revision,
                "host activated a member instruction"
            );
            match serde_json::to_value(&receipt) {
                Ok(receipt) => rpc_result(
                    response_id,
                    serde_json::json!({
                        "identity": target.identity.as_str(),
                        "receipt": receipt,
                    }),
                ),
                Err(error) => rpc_error(
                    response_id,
                    -32603,
                    format!("failed to serialize the activation receipt: {error}"),
                ),
            }
        }
        Err(error) => {
            tracing::warn!(
                actor = INSTRUCTION_ACTIVATION_ACTOR,
                identity = %target.identity,
                namespace = %namespace,
                key = %key,
                activation_id = %activation_id,
                admission_code = ?error.admission_code(),
                error = %error,
                "host member instruction activation refused"
            );
            member_instruction_error_response(response_id, error)
        }
    }
}

/// `meta/member_instruction_activations`: read the durable instruction
/// activation records of the member's current session.
///
/// Params: `identity`, plus Meerkat's read query fields `namespace`, `key`,
/// `offset` and `limit` (default 100). The result is `{identity, page}` with
/// Meerkat's `InstructionActivationReadPage`.
pub(super) async fn handle_member_instruction_activations(
    mob: &MobEntryRef<'_>,
    ctx: &IdentityFirstContext,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let mut query_fields = serde_json::Map::new();
    for field in ["namespace", "key", "offset", "limit"] {
        if let Some(value) = params.get(field).filter(|value| !value.is_null()) {
            query_fields.insert(field.to_string(), value.clone());
        }
    }
    let query: meerkat_core::InstructionActivationReadQuery =
        match serde_json::from_value(Value::Object(query_fields)) {
            Ok(query) => query,
            Err(error) => {
                return rpc_error(response_id, -32602, format!("invalid query: {error}"));
            }
        };
    let target =
        match resolve_operator_target(mob, ctx.runtime.runtime(), params, &response_id).await {
            Ok(target) => target,
            Err(response) => return *response,
        };
    let member = crate::member_comms_id::mob_member_id(target.identity.as_str());
    match mob
        .mob_handle()
        .read_member_instruction_activations(&member, query)
        .await
    {
        Ok(page) => match serde_json::to_value(&page) {
            Ok(page) => rpc_result(
                response_id,
                serde_json::json!({ "identity": target.identity.as_str(), "page": page }),
            ),
            Err(error) => rpc_error(
                response_id,
                -32603,
                format!("failed to serialize the activation page: {error}"),
            ),
        },
        Err(error) => member_instruction_error_response(response_id, error),
    }
}

// ---------------------------------------------------------------------------
// Operator instructions (host verbs; never agent tools)
// ---------------------------------------------------------------------------

/// The audit actor for host-written operator instructions.
const OPERATOR_INSTRUCTION_ACTOR: &str = "host";

/// The members an operator instruction selects, as Meta's host verbs name
/// them: every member of the gateway's mob, the members of one profile, or
/// one identity. A target refuses a field its kind does not have (`Mob` is a
/// struct variant for that: serde lets a unit variant ignore the fields
/// beside its tag), so an identity or profile sent with the mob kind never
/// widens a write to every member.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum InstructionTargetParams {
    Mob {},
    Profile { profile: String },
    Member { identity: String },
}

/// Params of `meta/set_instruction`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SetInstructionParams {
    namespace: meerkat_core::InstructionNamespace,
    key: meerkat_core::InstructionKey,
    revision: meerkat_core::InstructionRevision,
    body: String,
    #[serde(default)]
    content_sha256: Option<meerkat_core::InstructionContentDigest>,
    target: InstructionTargetParams,
}

/// Params of `meta/revoke_instruction`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeInstructionParams {
    namespace: meerkat_core::InstructionNamespace,
    key: meerkat_core::InstructionKey,
    revision: meerkat_core::InstructionRevision,
}

/// Params of `meta/instruction_status`; every field is optional.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct InstructionStatusParams {
    #[serde(default)]
    namespace: Option<meerkat_core::InstructionNamespace>,
    #[serde(default)]
    key: Option<meerkat_core::InstructionKey>,
    #[serde(default)]
    identity: Option<String>,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    offset: Option<u64>,
    #[serde(default)]
    limit: Option<u64>,
}

/// A record's target as Meta's host verbs name it: a member target names the
/// member's Meta identity, and carries Meerkat's fork scope when the record
/// was written for the member and the forks of its fork family (left out
/// when false, so a record for the member alone reads as it always did).
#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum InstructionTargetView {
    Mob,
    Profile {
        profile: String,
    },
    Member {
        identity: String,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        include_forks: bool,
    },
}

impl From<meerkat_contracts::WireInstructionTarget> for InstructionTargetView {
    fn from(target: meerkat_contracts::WireInstructionTarget) -> Self {
        match target {
            meerkat_contracts::WireInstructionTarget::Mob {} => Self::Mob,
            meerkat_contracts::WireInstructionTarget::Profile { profile } => {
                Self::Profile { profile }
            }
            // Meta's status view names a member target by its Meta identity
            // and shows the record's fork scope as Meerkat holds it. Meta's
            // own write verb cannot set the scope.
            meerkat_contracts::WireInstructionTarget::Member {
                agent_identity,
                include_forks,
            } => Self::Member {
                identity: crate::member_comms_id::durable_identity_for_roster_member(
                    &agent_identity,
                ),
                include_forks,
            },
        }
    }
}

/// One desired record of the gateway's mob, in Meerkat's wire form but for
/// its target.
#[derive(Debug, serde::Serialize)]
struct InstructionRecordView {
    namespace: meerkat_core::InstructionNamespace,
    key: meerkat_core::InstructionKey,
    revision: meerkat_core::InstructionRevision,
    effect: meerkat_core::InstructionEffect,
    target: InstructionTargetView,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_sha256: Option<meerkat_core::InstructionContentDigest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body_bytes: Option<u64>,
}

/// One member's status, in Meerkat's wire form but named by its Meta
/// identity.
#[derive(Debug, serde::Serialize)]
struct MemberInstructionStatusView {
    identity: String,
    profile: String,
    residency: meerkat_contracts::WireInstructionResidency,
    delivery: meerkat_contracts::WireMemberInstructionDelivery,
    slots: Vec<meerkat_contracts::WireMemberInstructionSlot>,
    effective_read: meerkat_contracts::WireInstructionEffectiveRead,
    live_channel_open: bool,
}

/// The result of `meta/instruction_status`: Meerkat's status page with every
/// roster member id mapped back to its Meta identity.
#[derive(Debug, serde::Serialize)]
struct InstructionStatusView {
    mob_id: String,
    generation: u64,
    desired: Vec<InstructionRecordView>,
    members: Vec<MemberInstructionStatusView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<u64>,
}

impl From<meerkat_contracts::MobInstructionStatusResult> for InstructionStatusView {
    fn from(page: meerkat_contracts::MobInstructionStatusResult) -> Self {
        let meerkat_contracts::MobInstructionStatusResult {
            mob_id,
            generation,
            desired,
            members,
            next_offset,
        } = page;
        Self {
            mob_id,
            generation,
            desired: desired
                .into_iter()
                .map(|record| {
                    let meerkat_contracts::WireInstructionRecord {
                        namespace,
                        key,
                        revision,
                        effect,
                        target,
                        content_sha256,
                        body_bytes,
                    } = record;
                    InstructionRecordView {
                        namespace,
                        key,
                        revision,
                        effect,
                        target: target.into(),
                        content_sha256,
                        body_bytes,
                    }
                })
                .collect(),
            members: members
                .into_iter()
                .map(|member| {
                    let meerkat_contracts::WireMemberInstructionStatus {
                        agent_identity,
                        profile,
                        residency,
                        delivery,
                        slots,
                        effective_read,
                        live_channel_open,
                    } = member;
                    MemberInstructionStatusView {
                        identity: crate::member_comms_id::durable_identity_for_roster_member(
                            &agent_identity,
                        ),
                        profile,
                        residency,
                        delivery,
                        slots,
                        effective_read,
                        live_channel_open,
                    }
                })
                .collect(),
            next_offset,
        }
    }
}

/// The params of an operator-instruction verb, or the `-32602` refusal of
/// params that do not parse. Absent params read as an empty object.
fn instruction_params<T: serde::de::DeserializeOwned>(
    params: &Value,
    response_id: &Value,
) -> Result<T, Box<JsonRpcResponse>> {
    let params = match params {
        Value::Null => Value::Object(serde_json::Map::new()),
        params => params.clone(),
    };
    serde_json::from_value(params).map_err(|error| {
        Box::new(rpc_error(
            response_id.clone(),
            -32602,
            format!("invalid params: {error}"),
        ))
    })
}

/// The JSON-RPC answer of an operator-instruction failure, as Meerkat's
/// `mob/*` verbs answer it: a typed refusal is `-32602` (a malformed
/// instruction history `-32603`, the server's fault) carrying its closed
/// code in `data.instruction_set_code`; a mob that could not answer keeps
/// Meerkat's own code and data.
fn operator_instruction_error_response(
    response_id: Value,
    error: &meerkat_mob::OperatorInstructionError,
) -> JsonRpcResponse {
    if let meerkat_mob::OperatorInstructionError::Mob(mob_error) = error {
        return super::mob_methods::mob_declaration_error(response_id, mob_error);
    }
    let Some(code) = error.code() else {
        return rpc_error(response_id, -32603, error.to_string());
    };
    let rpc_code = match code {
        meerkat_core::InstructionSetErrorCode::MalformedInstructionHistory => -32603,
        _ => -32602,
    };
    match serde_json::to_value(meerkat_contracts::InstructionSetErrorData {
        instruction_set_code: code,
    }) {
        Ok(data) => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: rpc_code,
                message: error.to_string(),
                data: Some(data),
            }),
        },
        Err(serialize_error) => rpc_error(
            response_id,
            -32603,
            format!("failed to serialize the operator-instruction refusal: {serialize_error}"),
        ),
    }
}

/// The refusal of a host write or revoke in a namespace the platform keeps
/// for itself (`meerkat.identity.`, where an agent's own instructions are
/// recorded): `-32602` with Meerkat's closed code `invalid_request`, and
/// nothing is written. `None` for every other namespace.
fn reserved_instruction_namespace_refusal(
    response_id: &Value,
    namespace: &meerkat_core::InstructionNamespace,
) -> Option<JsonRpcResponse> {
    if !crate::identity_first::runtime::is_reserved_instruction_namespace(namespace.as_str()) {
        return None;
    }
    Some(operator_instruction_error_response(
        response_id.clone(),
        &meerkat_mob::OperatorInstructionError::Refused(
            meerkat_core::InstructionWriteError::InvalidRequest(format!(
                "the instruction namespace {namespace} is reserved: namespaces that start with \
                 {} hold each agent's own instructions, which change with the agent's spec",
                crate::identity_first::runtime::RESERVED_INSTRUCTION_NAMESPACE_PREFIX
            )),
        ),
    ))
}

/// The answer of a committed or repeated write: Meerkat's receipt, which
/// names no member.
fn operator_instruction_receipt_response(
    response_id: Value,
    receipt: &meerkat_mob::OperatorInstructionReceipt,
) -> JsonRpcResponse {
    match serde_json::to_value(receipt.to_wire()) {
        Ok(receipt) => rpc_result(response_id, receipt),
        Err(error) => rpc_error(
            response_id,
            -32603,
            format!("failed to serialize the operator-instruction receipt: {error}"),
        ),
    }
}

/// `meta/set_instruction`: write one operator instruction for the members its
/// target selects in the gateway's mob, through Meerkat's
/// `MobHandle::set_operator_instruction`.
///
/// Params: `namespace`, `key`, `revision`, `body`, optional `content_sha256`,
/// and `target`: `{kind: "mob"}`, `{kind: "profile", profile}` or `{kind:
/// "member", identity}`. A member target's identity is resolved through the
/// identity-control gate the other operator verbs use and reaches Meerkat as
/// the identity's roster member. The result is Meerkat's write receipt; the
/// members receive the instruction asynchronously, and
/// `meta/instruction_status` reports it.
pub(super) async fn handle_set_instruction(
    mob: &MobEntryRef<'_>,
    ctx: &IdentityFirstContext,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let params: SetInstructionParams = match instruction_params(params, &response_id) {
        Ok(params) => params,
        Err(response) => return *response,
    };
    if let Some(refusal) = reserved_instruction_namespace_refusal(&response_id, &params.namespace) {
        return refusal;
    }
    let target = match params.target {
        InstructionTargetParams::Mob {} => meerkat_mob::OperatorInstructionTarget::Mob,
        InstructionTargetParams::Profile { profile } => {
            meerkat_mob::OperatorInstructionTarget::Profile {
                profile: meerkat_mob::ProfileName::from(profile),
            }
        }
        InstructionTargetParams::Member { identity } => {
            let resolved = match resolve_operator_identity(
                mob,
                ctx.runtime.runtime(),
                &identity,
                &response_id,
            )
            .await
            {
                Ok(resolved) => resolved,
                Err(response) => return *response,
            };
            // The host verb names one agent's own instructions: the record
            // is that member's alone.
            meerkat_mob::OperatorInstructionTarget::Member {
                agent_identity: crate::member_comms_id::roster_member_id_for_identity(
                    resolved.identity.as_str(),
                ),
                include_forks: false,
            }
        }
    };
    let write = meerkat_mob::OperatorInstructionWrite {
        slot: meerkat_core::InstructionSlot {
            namespace: params.namespace,
            key: params.key,
        },
        revision: params.revision,
        body: params.body,
        content_sha256: params.content_sha256,
        target,
    };
    let slot = write.slot.clone();
    let revision = write.revision;
    match mob.mob_handle().set_operator_instruction(write).await {
        Ok(receipt) => {
            tracing::info!(
                actor = OPERATOR_INSTRUCTION_ACTOR,
                namespace = %slot.namespace,
                key = %slot.key,
                revision = %revision,
                disposition = ?receipt.disposition,
                generation = receipt.generation,
                matched_members = receipt.matched_members,
                "host wrote an operator instruction"
            );
            operator_instruction_receipt_response(response_id, &receipt)
        }
        Err(error) => {
            tracing::warn!(
                actor = OPERATOR_INSTRUCTION_ACTOR,
                namespace = %slot.namespace,
                key = %slot.key,
                revision = %revision,
                code = ?error.code(),
                error = %error,
                "host operator instruction write refused"
            );
            operator_instruction_error_response(response_id, &error)
        }
    }
}

/// `meta/revoke_instruction`: revoke one operator instruction of the
/// gateway's mob at a higher revision, through Meerkat's
/// `MobHandle::revoke_operator_instruction`; the record keeps its target.
///
/// Params: `namespace`, `key` and `revision`. The result is Meerkat's write
/// receipt.
pub(super) async fn handle_revoke_instruction(
    mob: &MobEntryRef<'_>,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let params: RevokeInstructionParams = match instruction_params(params, &response_id) {
        Ok(params) => params,
        Err(response) => return *response,
    };
    if let Some(refusal) = reserved_instruction_namespace_refusal(&response_id, &params.namespace) {
        return refusal;
    }
    let slot = meerkat_core::InstructionSlot {
        namespace: params.namespace,
        key: params.key,
    };
    match mob
        .mob_handle()
        .revoke_operator_instruction(slot.clone(), params.revision)
        .await
    {
        Ok(receipt) => {
            tracing::info!(
                actor = OPERATOR_INSTRUCTION_ACTOR,
                namespace = %slot.namespace,
                key = %slot.key,
                revision = %params.revision,
                disposition = ?receipt.disposition,
                generation = receipt.generation,
                "host revoked an operator instruction"
            );
            operator_instruction_receipt_response(response_id, &receipt)
        }
        Err(error) => {
            tracing::warn!(
                actor = OPERATOR_INSTRUCTION_ACTOR,
                namespace = %slot.namespace,
                key = %slot.key,
                revision = %params.revision,
                code = ?error.code(),
                error = %error,
                "host operator instruction revoke refused"
            );
            operator_instruction_error_response(response_id, &error)
        }
    }
}

/// `meta/instruction_status`: the gateway's mob's operator instructions and
/// one page of members, through Meerkat's
/// `MobHandle::operator_instruction_status`, read from committed state
/// without waking a member.
///
/// Params, all optional: `namespace` and `key` (the records of one namespace
/// or slot), `identity` (one member, resolved through the identity-control
/// gate) or `profile` (the members of one profile), `offset` and `limit` (1
/// to 200 members, 100 when absent). The result is Meerkat's status page
/// with each member named by its Meta `identity`, in the member rows and in
/// a member target.
pub(super) async fn handle_instruction_status(
    mob: &MobEntryRef<'_>,
    ctx: &IdentityFirstContext,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let params: InstructionStatusParams = match instruction_params(params, &response_id) {
        Ok(params) => params,
        Err(response) => return *response,
    };
    let agent_identity = match params.identity.as_deref() {
        None => None,
        Some(identity) => {
            match resolve_operator_identity(mob, ctx.runtime.runtime(), identity, &response_id)
                .await
            {
                Ok(resolved) => Some(crate::member_comms_id::roster_member_id_for_identity(
                    resolved.identity.as_str(),
                )),
                Err(response) => return *response,
            }
        }
    };
    let query = meerkat_mob::OperatorInstructionStatusQuery {
        namespace: params.namespace,
        key: params.key,
        agent_identity,
        profile: params.profile.map(meerkat_mob::ProfileName::from),
        offset: params
            .offset
            .map_or(0, |offset| usize::try_from(offset).unwrap_or(usize::MAX)),
        limit: params
            .limit
            .map(|limit| usize::try_from(limit).unwrap_or(usize::MAX)),
    };
    match mob.mob_handle().operator_instruction_status(query).await {
        Ok(page) => match serde_json::to_value(InstructionStatusView::from(page.to_wire())) {
            Ok(status) => rpc_result(response_id, status),
            Err(error) => rpc_error(
                response_id,
                -32603,
                format!("failed to serialize the operator-instruction status: {error}"),
            ),
        },
        Err(error) => operator_instruction_error_response(response_id, &error),
    }
}

/// `meta/compact_member`: force one compaction on a member's next turn via
/// a temporary profile-level threshold floor, then restore the original
/// threshold.
pub(super) async fn handle_compact_member(
    mob: &MobEntryRef<'_>,
    ctx: &IdentityFirstContext,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let identity_rt = ctx.runtime.runtime();
    let Some(floors) = ctx.compaction_floors.as_ref() else {
        return rpc_error(
            response_id,
            OPERATOR_VERB_UNAVAILABLE_CODE,
            "compact_member is not wired on this gateway: the identity bridge's compaction-floor \
             registry was not threaded into the RPC context"
                .to_string(),
        );
    };
    let floor_tokens = match optional_u64_param(params, "floor_tokens") {
        Ok(value) => value.unwrap_or(DEFAULT_COMPACT_FLOOR_TOKENS),
        Err(message) => return rpc_error(response_id, -32602, message),
    };
    let Some(floor) = NonZeroU64::new(floor_tokens) else {
        return rpc_error(
            response_id,
            -32602,
            "floor_tokens must be greater than 0".to_string(),
        );
    };
    let timeout_ms = match optional_u64_param(params, "timeout_ms") {
        Ok(value) => value.unwrap_or(DEFAULT_COMPACT_TIMEOUT_MS),
        Err(message) => return rpc_error(response_id, -32602, message),
    };
    let target = match resolve_operator_target(mob, identity_rt, params, &response_id).await {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let Some(observer) = mob
        .mob_runtime()
        .committed_boundary_recoverer()
        .and_then(|owner| owner.runtime_completion_observer())
    else {
        return rpc_error(
            response_id,
            OPERATOR_VERB_UNAVAILABLE_CODE,
            "compact_member requires the persistent session owner's exact completion observer"
                .to_string(),
        );
    };
    let operation = CompactOperation {
        ctx: ctx.clone(),
        identity: target.identity,
        expected_alias: target.expected_alias,
        observer,
        admission: Arc::new(IdentityCompactionAdmission),
        floors: Arc::clone(floors),
        floor,
        timeout_ms,
        response_id: response_id.clone(),
        operation_id: meerkat_core::SessionId::new().to_string(),
    };
    let (early_tx, mut early_rx) = tokio::sync::oneshot::channel();
    let owned =
        identity_rt.run_tracked_foreground(async move { Ok(operation.run(early_tx).await) });
    tokio::pin!(owned);
    tokio::select! {
        biased;
        Ok(response) = &mut early_rx => response,
        result = &mut owned => match result {
            Ok(response) => response,
            Err(error) => identity_error_response(response_id, &error),
        }
    }
}

#[async_trait::async_trait]
trait CompactCompletionObserver: Send + Sync {
    async fn observe(
        &self,
        session_id: &meerkat_core::SessionId,
        key: &str,
        input_id: &mut Option<meerkat_core::lifecycle::InputId>,
    ) -> Result<Option<meerkat_runtime::CompletionOutcome>, meerkat_runtime::RuntimeDriverError>;
}

#[async_trait::async_trait]
trait CompactAdmission: Send + Sync {
    async fn dispatch(
        &self,
        runtime: &crate::identity_first::IdentityRuntime,
        identity: &AgentIdentity,
        incarnation: &crate::identity_first::runtime::CapturedIncarnation,
        input: &crate::identity_first::DispatchInput,
    ) -> Result<
        crate::identity_first::runtime::DispatchOutcome,
        crate::identity_first::IdentityRuntimeError,
    >;
}

struct IdentityCompactionAdmission;

#[async_trait::async_trait]
impl CompactAdmission for IdentityCompactionAdmission {
    async fn dispatch(
        &self,
        runtime: &crate::identity_first::IdentityRuntime,
        identity: &AgentIdentity,
        incarnation: &crate::identity_first::runtime::CapturedIncarnation,
        input: &crate::identity_first::DispatchInput,
    ) -> Result<
        crate::identity_first::runtime::DispatchOutcome,
        crate::identity_first::IdentityRuntimeError,
    > {
        runtime
            .dispatch_with_expected_incarnation(identity, None, Some(incarnation), input)
            .await
    }
}

fn compaction_admission_is_uncertain(error: &crate::identity_first::IdentityRuntimeError) -> bool {
    use crate::identity_first::{ActorCallObservation, IdentityRuntimeError};
    !matches!(
        error,
        IdentityRuntimeError::AdmissionBacklogFull { .. }
            | IdentityRuntimeError::ReloadRequired { .. }
            | IdentityRuntimeError::IdentityUnresumable { .. }
            | IdentityRuntimeError::IdentityHistoryUnavailable { .. }
            | IdentityRuntimeError::IdentityWakeRetryable { .. }
            | IdentityRuntimeError::IdentityHostAdopted { .. }
            | IdentityRuntimeError::IdentityStoreOwned { .. }
            | IdentityRuntimeError::IdentityArchived { .. }
            | IdentityRuntimeError::WakeHeld { .. }
            | IdentityRuntimeError::InvalidState { .. }
            | IdentityRuntimeError::StaleRuntimeAlias { .. }
            | IdentityRuntimeError::PostAdmissionSuperseded { .. }
            | IdentityRuntimeError::ActorLoopStalled {
                observation: ActorCallObservation::BeforeCall,
                ..
            }
            | IdentityRuntimeError::ActorTerminated {
                observation: ActorCallObservation::BeforeCall,
                ..
            }
    )
}

#[async_trait::async_trait]
impl CompactCompletionObserver for meerkat_runtime::MeerkatMachine {
    async fn observe(
        &self,
        session_id: &meerkat_core::SessionId,
        key: &str,
        input_id: &mut Option<meerkat_core::lifecycle::InputId>,
    ) -> Result<Option<meerkat_runtime::CompletionOutcome>, meerkat_runtime::RuntimeDriverError>
    {
        use meerkat_runtime::SessionServiceRuntimeExt;
        if input_id.is_none() {
            *input_id = self
                .input_state_by_idempotency_key(session_id, key)
                .await?
                .map(|state| state.state.input_id);
        }
        match input_id.as_ref() {
            Some(id) => self.input_terminal_completion(session_id, id).await,
            None => Ok(None),
        }
    }
}

struct CompactOperation {
    ctx: IdentityFirstContext,
    identity: AgentIdentity,
    expected_alias: Option<String>,
    observer: Arc<dyn CompactCompletionObserver>,
    admission: Arc<dyn CompactAdmission>,
    floors: Arc<crate::identity_first::CompactionFloorRegistry>,
    floor: NonZeroU64,
    timeout_ms: u64,
    response_id: Value,
    operation_id: String,
}

/// What a restoring rebuild that failed left of the call's temporary
/// threshold ([`CompactOperation::failed_restore`]).
enum FailedRestore {
    /// The rebuild's step took the threshold off the member's seat, and
    /// the rebuild failed after that: at the wake of the member, or at a
    /// read of the member it woke.
    ThresholdOff,
    /// The threshold may still be on a seat of the identity, and the
    /// call's registry entry owes its removal.
    MayRemain,
    /// Another incarnation replaced the member, on another session or by
    /// none: no seat carries the threshold.
    Replaced,
}

impl FailedRestore {
    /// What the call's answer says of the restoring rebuild that failed
    /// with `error`. `may_still_be_on` is the end of an answer whose call
    /// may have left its threshold on the member
    /// ([`CompactOperation::may_still_be_on`]).
    fn answer(&self, error: &impl std::fmt::Display, may_still_be_on: &str) -> String {
        match self {
            Self::ThresholdOff => format!(
                "the temporary threshold was taken off the member, and its rebuild failed after \
                 that ({error})"
            ),
            Self::MayRemain => format!(
                "the member could not be rebuilt at its original threshold ({error}); \
                 {may_still_be_on}"
            ),
            Self::Replaced => {
                format!("the member could not be rebuilt at its original threshold ({error})")
            }
        }
    }
}

impl CompactOperation {
    fn error(&self, kind: &str, stage: &str, detail: impl std::fmt::Display) -> JsonRpcResponse {
        self.error_with_data(kind, stage, detail, serde_json::Map::new())
    }

    fn error_with_data(
        &self,
        kind: &str,
        stage: &str,
        detail: impl std::fmt::Display,
        mut data: serde_json::Map<String, Value>,
    ) -> JsonRpcResponse {
        tracing::warn!(identity = %self.identity, operation_id = %self.operation_id,
            kind, stage, %detail, "compaction operation did not report completed restoration");
        data.insert("kind".to_string(), serde_json::json!(kind));
        data.insert("stage".to_string(), serde_json::json!(stage));
        data.insert(
            "operation_id".to_string(),
            serde_json::json!(self.operation_id),
        );
        data.insert(
            "identity".to_string(),
            serde_json::json!(self.identity.as_str()),
        );
        JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: self.response_id.clone(),
            result: None,
            error: Some(JsonRpcError {
                code: -32000,
                message: detail.to_string(),
                data: Some(Value::Object(data)),
            }),
        }
    }

    /// The words every answer ends with whose call may have left its
    /// temporary threshold on the member.
    const MAY_STILL_BE_ON: &str = "the temporary threshold may still be on the member";

    /// The clause that goes before [`Self::MAY_STILL_BE_ON`] where the
    /// identity records' store keeps no record of the threshold across a
    /// restart.
    const FORGOTTEN_AT_A_RESTART: &str = "a gateway restart forgets that its removal is owed";

    /// The end of an answer whose call ends with the removal of its
    /// temporary threshold owed: [`Self::MAY_STILL_BE_ON`], and before it,
    /// where the identity records' store answered that it keeps no record
    /// of the threshold across a restart (it keeps none, or only for the
    /// life of the process), that a gateway restart forgets the removal
    /// that is owed. A store that keeps the record across restarts, and a
    /// store this process has not yet asked, add nothing. An answer given
    /// while the call's operation goes on, or for an entry that owes
    /// nothing, ends with [`Self::MAY_STILL_BE_ON`] alone: no removal is
    /// owed there.
    fn may_still_be_on(&self) -> String {
        use crate::identity_first::runtime::FloorRecordKeeping;
        use crate::runtime::RecordRetention;
        match self.ctx.runtime.runtime().compaction_floor_record_keeping() {
            FloorRecordKeeping::NotAsked | FloorRecordKeeping::Kept(RecordRetention::Durable) => {
                Self::MAY_STILL_BE_ON.to_string()
            }
            FloorRecordKeeping::NotKept | FloorRecordKeeping::Kept(RecordRetention::Process) => {
                format!(
                    "{}; {}",
                    Self::FORGOTTEN_AT_A_RESTART,
                    Self::MAY_STILL_BE_ON
                )
            }
        }
    }

    /// The call ends without having taken its temporary threshold off the
    /// seat its first rebuild made, on the session `session_id`: its
    /// restoring rebuild was refused, or another incarnation replaced the
    /// member. Where the threshold may still be on a seat of the identity
    /// (`IdentityRuntime::compaction_floor_may_remain`: Core holds a
    /// member on that session, or cannot say) the call's entry is kept
    /// with the removal owed, for the next call for the identity to finish
    /// it, and the answer says so; otherwise the entry goes. Answers which.
    async fn leave_threshold(
        &self,
        runtime: &crate::identity_first::IdentityRuntime,
        session_id: &meerkat_core::SessionId,
    ) -> bool {
        if runtime
            .compaction_floor_may_remain(&self.identity, session_id)
            .await
        {
            self.floors
                .owe_removal(&self.identity, &self.operation_id, self.floor);
            true
        } else {
            self.floors.clear_owned(&self.identity, &self.operation_id);
            runtime
                .settle_compaction_floor_record(&self.floors, &self.identity)
                .await;
            false
        }
    }

    /// A restoring rebuild of the call failed. Its step clears the call's
    /// entry once it has taken the threshold off, so an entry that is gone
    /// says the threshold is off and the rebuild failed after that. An
    /// entry that is still there owes the removal where the threshold may
    /// remain, and goes otherwise ([`Self::leave_threshold`]).
    ///
    /// The reading errs towards the words. A step that answered a failure
    /// although Core carried it out (the member reads seated at the next
    /// generation, without the threshold) leaves the entry in place, and so
    /// is answered as a threshold that may remain, with the removal owed:
    /// the next call's removal then seats the member once more than was
    /// needed.
    async fn failed_restore(
        &self,
        runtime: &crate::identity_first::IdentityRuntime,
        session_id: &meerkat_core::SessionId,
    ) -> FailedRestore {
        if self.floors.get(&self.identity).is_none() {
            FailedRestore::ThresholdOff
        } else if self.leave_threshold(runtime, session_id).await {
            FailedRestore::MayRemain
        } else {
            FailedRestore::Replaced
        }
    }

    /// A call that another incarnation of the member superseded rebuilds
    /// nothing; `detail` says how it was superseded, and the answer ends
    /// with [`Self::MAY_STILL_BE_ON`] where the threshold may remain
    /// ([`Self::leave_threshold`]).
    async fn superseded(
        &self,
        runtime: &crate::identity_first::IdentityRuntime,
        session_id: &meerkat_core::SessionId,
        stage: &str,
        detail: &str,
    ) -> JsonRpcResponse {
        if self.leave_threshold(runtime, session_id).await {
            self.error(
                "compact_member_superseded",
                stage,
                format!("{detail}; {}", self.may_still_be_on()),
            )
        } else {
            self.error("compact_member_superseded", stage, detail)
        }
    }

    async fn run(self, early_tx: tokio::sync::oneshot::Sender<JsonRpcResponse>) -> JsonRpcResponse {
        let Ok(_operation_guard) = self.floors.operation_lock(&self.identity).try_lock_owned()
        else {
            return self.error(
                "compact_member_busy",
                "admission",
                "compaction already owns this member",
            );
        };
        let runtime = self.ctx.runtime.runtime();
        // What a stopped process left: a compaction floor it recorded and
        // did not take off again is owed in the registry before this call
        // reads it.
        runtime.owe_recorded_compaction_floors(&self.floors).await;
        // An earlier call for the identity ended with its temporary
        // threshold possibly still on the member, and was entitled to take
        // it off: that removal comes first. It is a step of its own and is
        // not left to this call's first rebuild, whose seat would replace
        // the earlier threshold anyway: a call that fails before that
        // rebuild, or at it, then leaves nothing of the earlier call
        // behind.
        if self.floors.owed_removal(&self.identity).is_some() {
            if let Err(removal) = runtime.take_off_owed_compaction_floor(&self.identity).await {
                return self.error(
                    "compact_member_busy",
                    "admission",
                    format!(
                        "an earlier call's temporary threshold could not be taken off the member \
                         ({removal}); {}",
                        self.may_still_be_on()
                    ),
                );
            }
            self.floors.settle_owed_removal(&self.identity);
            runtime
                .settle_compaction_floor_record(&self.floors, &self.identity)
                .await;
        }
        // An entry that owes nothing belongs to a call that ended with no
        // right to rebuild the member: its maintenance turn may still run,
        // and its threshold is on the member's seat.
        if self.floors.get(&self.identity).is_some() {
            return self.error(
                "compact_member_busy",
                "admission",
                format!(
                    "a prior compaction floor remains unsettled; {}",
                    Self::MAY_STILL_BE_ON
                ),
            );
        }
        let initial = match runtime.capture_incarnation(&self.identity).await {
            Ok(initial) => initial,
            Err(error) => return identity_error_response(self.response_id.clone(), &error),
        };
        let before_session = match runtime.status(&self.identity).await {
            Ok(status) => match status.session_id {
                Some(session) => session,
                None => {
                    return self.error(
                        "compact_member_refused",
                        "before",
                        "member has no durable session",
                    );
                }
            },
            Err(error) => return identity_error_response(self.response_id.clone(), &error),
        };
        let before = match self.ctx.transcript_edit_service.as_ref() {
            Some(service) => match tokio::time::timeout(
                COMPACT_TIMEOUT_EVIDENCE_BUDGET,
                read_transcript_facts(service, &before_session),
            )
            .await
            {
                Ok(Ok(facts)) => Some(facts),
                Ok(Err(error)) => {
                    return self.error("compact_member_observation_failed", "before", error);
                }
                Err(_) => {
                    return self.error(
                        "compact_member_observation_failed",
                        "before",
                        "preparation transcript read timed out; no floor installed",
                    );
                }
            },
            None => None,
        };
        let (session_id, incarnation) = match runtime
            .rebuild_compaction_owner(
                &self.identity,
                &initial,
                self.expected_alias.as_deref(),
                crate::identity_first::bridge::CompactionFloorChange {
                    registry: &self.floors,
                    operation_id: &self.operation_id,
                    floor: Some(self.floor),
                },
            )
            .await
        {
            Ok(owner) => owner,
            // The rebuild takes the threshold off the member's seat again
            // when it fails once its first step was asked; where it could
            // not, or cannot tell, the answer says so, and the rebuild kept
            // this call's registry entry with the removal owed.
            Err(failure) => {
                return match failure.floor_left_on_seat {
                    None => self.error(
                        "compact_member_rebuild_failed",
                        "floor_install",
                        failure.error,
                    ),
                    Some(reason) => self.error(
                        "compact_member_rebuild_failed",
                        "floor_install",
                        format!("{}; {reason}; {}", failure.error, self.may_still_be_on()),
                    ),
                };
            }
        };
        let key = format!("meta-compact:{}", self.operation_id);
        let input = crate::identity_first::DispatchInput::system(
            "[meta-gateway operator verb compact_member] Maintenance turn: transcript compaction \
             was forced for this turn. Reply with a brief acknowledgement only.",
        )
        .with_idempotency(&key)
        .with_correlation(&self.operation_id);
        let mut early_tx = Some(early_tx);
        let mut had_observation_failure = false;
        let observed_incarnation = match self
            .admission
            .dispatch(runtime, &self.identity, &incarnation, &input)
            .await
        {
            Ok(admission) if admission.session_id.as_ref() == Some(&session_id) => {
                admission.incarnation
            }
            Ok(_) => {
                return self
                    .superseded(
                        runtime,
                        &session_id,
                        "dispatch",
                        "maintenance session changed",
                    )
                    .await;
            }
            Err(error) if compaction_admission_is_uncertain(&error) => {
                had_observation_failure = true;
                let mut data = serde_json::Map::new();
                if let Some(observation) = error.structured_data() {
                    data.insert("admission_observation".to_string(), observation);
                }
                // The early answer is the only one this caller gets, and the
                // threshold is on the member while the operation goes on.
                if let Some(sender) = early_tx.take() {
                    let response = self.error_with_data(
                        "compact_member_admission_pending",
                        "admission_pending",
                        format!(
                            "maintenance admission outcome is unknown: {error}; original key and \
                             cleanup ownership retained without resubmission; {}",
                            Self::MAY_STILL_BE_ON
                        ),
                        data,
                    );
                    let _ = sender.send(response);
                }
                incarnation
            }
            // The turn was not admitted and will not run: no compaction
            // comes, and the threshold the first rebuild seated must not
            // outlive the call. The member is rebuilt at its original
            // threshold before the refusal is answered, as after a turn
            // that ended for good; the answer's stage says which it was.
            Err(error) => {
                return match runtime
                    .rebuild_compaction_owner(
                        &self.identity,
                        &incarnation,
                        None,
                        crate::identity_first::bridge::CompactionFloorChange {
                            registry: &self.floors,
                            operation_id: &self.operation_id,
                            floor: None,
                        },
                    )
                    .await
                {
                    Ok(_) => self.error(
                        "compact_member_admission_failed",
                        "profile_restored",
                        format!("{error}; member rebuilt at its original threshold"),
                    ),
                    Err(crate::identity_first::runtime::CompactionRebuildError {
                        error: restore,
                        ..
                    }) => match self.failed_restore(runtime, &session_id).await {
                        // Another incarnation replaced the member: no seat
                        // carries the threshold, and the refused admission
                        // is answered as it always was.
                        FailedRestore::Replaced => {
                            self.error("compact_member_admission_failed", "dispatch", error)
                        }
                        left => self.error(
                            "compact_member_rebuild_failed",
                            "profile_restore",
                            format!(
                                "the maintenance turn was not admitted ({error}); {}",
                                left.answer(&restore, &self.may_still_be_on())
                            ),
                        ),
                    },
                };
            }
        };
        let deadline = tokio::time::Instant::now() + Duration::from_millis(self.timeout_ms);
        let secondary_deadline = deadline + COMPACT_TIMEOUT_EVIDENCE_BUDGET;
        let mut timed_out = false;
        let mut input_id = None;
        let outcome = loop {
            if !matches!(
                runtime.capture_incarnation(&self.identity).await,
                Ok(current) if current == observed_incarnation
            ) {
                return self
                    .superseded(
                        runtime,
                        &session_id,
                        "terminal",
                        "maintenance incarnation changed; no rebuild attempted",
                    )
                    .await;
            }
            let now = tokio::time::Instant::now();
            timed_out |= now >= deadline;
            if now >= secondary_deadline
                && let Some(sender) = early_tx.take()
            {
                let response = self.error(
                    "compact_member_timeout",
                    "terminal_pending",
                    format!(
                        "compact_member maintenance turn did not complete within {}ms; exact \
                         terminal is pending/unknown; runtime retains completion and \
                         profile-cleanup ownership, no retire or rebuild attempted; {}",
                        self.timeout_ms,
                        Self::MAY_STILL_BE_ON
                    ),
                );
                let _ = sender.send(response);
            }
            let observation = self.observer.observe(&session_id, &key, &mut input_id);
            match tokio::time::timeout(COMPACT_TIMEOUT_EVIDENCE_BUDGET, observation).await {
                Ok(Ok(Some(outcome))) => {
                    timed_out |= tokio::time::Instant::now() >= deadline;
                    break outcome;
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    had_observation_failure = true;
                    tracing::warn!(identity = %self.identity, operation_id = %self.operation_id,
                        %error, "exact compaction terminal read failed; ownership retained");
                    if let Some(sender) = early_tx.take() {
                        let response = self.error(
                            "compact_member_observation_failed",
                            "terminal_pending",
                            format!(
                                "exact compaction terminal is unknown after read failure: \
                                 {error}; runtime retains completion and profile-cleanup \
                                 ownership, no retire or rebuild attempted; {}",
                                Self::MAY_STILL_BE_ON
                            ),
                        );
                        let _ = sender.send(response);
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(_) => {
                    tracing::warn!(identity = %self.identity, operation_id = %self.operation_id,
                        "exact compaction terminal read timed out; ownership retained");
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let failure_metadata = match &outcome {
            meerkat_runtime::CompletionOutcome::Abandoned { error, .. }
            | meerkat_runtime::CompletionOutcome::AbandonedWithError { error, .. }
            | meerkat_runtime::CompletionOutcome::CompletedWithFinalizationFailure { error }
            | meerkat_runtime::CompletionOutcome::RuntimeTerminated { error, .. } => {
                Some(serde_json::json!(error))
            }
            _ => None,
        };
        let terminal_error = compaction_terminal_class(&outcome, &session_id);
        // A terminal that ended the exact input for good without completing
        // it: the floor must not outlive the call, so the member is rebuilt
        // at its original threshold below, as after a completion, and the
        // failure is answered afterwards.
        let definite_failure = if let Some(class) = terminal_error {
            let deadline_detail = if timed_out {
                format!(
                    "maintenance turn did not complete within {}ms; ",
                    self.timeout_ms
                )
            } else {
                String::new()
            };
            let mut data = serde_json::Map::new();
            data.insert("completion_type".to_string(), serde_json::json!(class));
            data.insert(
                "observation_timed_out".to_string(),
                serde_json::json!(timed_out),
            );
            if let Some(error) = failure_metadata {
                data.insert("error".to_string(), error);
            }
            // A terminal that does not prove the input ended on the captured
            // session restores nothing: a rebuild could act under work that
            // still runs or runs again. The threshold stays on the member's
            // seat, and the answer says so.
            if !compaction_terminal_is_definite(&outcome) {
                return self.error_with_data(
                    "compact_member_completion_failed",
                    "terminal",
                    format!(
                        "compact_member {deadline_detail}exact input ended as {class}; profile \
                         restoration was not authorized; {}",
                        Self::MAY_STILL_BE_ON
                    ),
                    data,
                );
            }
            Some((class, deadline_detail, data))
        } else {
            None
        };
        if let Err(crate::identity_first::runtime::CompactionRebuildError { error, .. }) = runtime
            .rebuild_compaction_owner(
                &self.identity,
                &observed_incarnation,
                None,
                crate::identity_first::bridge::CompactionFloorChange {
                    registry: &self.floors,
                    operation_id: &self.operation_id,
                    floor: None,
                },
            )
            .await
        {
            // The answer says what the failed rebuild left of the
            // threshold: taken off, possibly still on the member (the
            // removal is then owed), or on no seat because another
            // incarnation replaced the member.
            let left = self.failed_restore(runtime, &session_id).await;
            return match definite_failure {
                Some((class, deadline_detail, data)) => self.error_with_data(
                    "compact_member_rebuild_failed",
                    "profile_restore",
                    format!(
                        "compact_member {deadline_detail}exact input ended as {class}; {}",
                        left.answer(&error, &self.may_still_be_on())
                    ),
                    data,
                ),
                None => self.error(
                    "compact_member_rebuild_failed",
                    "profile_restore",
                    left.answer(&error, &self.may_still_be_on()),
                ),
            };
        }
        if let Some((class, deadline_detail, data)) = definite_failure {
            return self.error_with_data("compact_member_completion_failed", "profile_restored", format!(
                "compact_member {deadline_detail}exact input ended as {class}; member rebuilt at its original threshold"
            ), data);
        }
        if timed_out {
            return self.error(
                "compact_member_timeout", "profile_restored",
                format!("compact_member maintenance turn did not complete within {}ms; the exact maintenance input completed after the observation deadline; member rebuilt at its original threshold", self.timeout_ms),
            );
        }
        if had_observation_failure {
            return self.error(
                "compact_member_observation_failed", "profile_restored",
                "maintenance observation failed before exact completion; the original input later completed and its profile was restored",
            );
        }
        let after = match self.ctx.transcript_edit_service.as_ref() {
            Some(service) => match read_transcript_facts(service, &session_id).await {
                Ok(facts) => Some(facts),
                Err(error) => {
                    return self.error("compact_member_observation_failed", "after", error);
                }
            },
            None => None,
        };
        let messages_before = before.as_ref().map(|(count, _, _)| *count);
        let messages_after = after.as_ref().map(|(count, _, _)| *count);
        rpc_result(
            self.response_id,
            serde_json::json!({
                "identity": self.identity.as_str(),
                "session_id": session_id.to_string(),
                "floor_tokens": self.floor.get(),
                "messages_before": messages_before,
                "messages_after": messages_after,
                "compaction_applied": messages_before.zip(messages_after).map(|(before, after)| after < before),
                "head_revision": after.as_ref().and_then(|(_, head, _)| head.clone()),
                "last_rewrite_reason": after.as_ref().and_then(|(_, _, reason)| reason.clone()),
            }),
        )
    }
}

/// Tear the identity's live member down and re-materialize it onto the SAME
/// durable session, forcing a fresh agent build.
///
/// A test path for the quiesce-and-rebuild cycle: retire tears the member
/// down to roster absence with the durable session preserved; `restore_flow`
/// then re-registers the identity from its current spec and resumes the SAME
/// session through the bridge's spawn-spec build, where a build-time input
/// like the armed compaction floor applies. Identity respawn
/// (`respawn_identity_in_place_tracked`) rebuilds too: it retires the
/// identity's Core member and wakes it onto the same session at a new Core
/// generation (see `IdentityRuntime::respawn_locked`).
///
/// A Dormant/never-materialized identity skips the retire and goes straight
/// to materialization. Deliberately NOT `restore_flow`: that is fleet-scoped
/// (it overwrites the runtime's desired peer edges from the roster it is
/// handed), while this verb must touch exactly one identity. The wake resumes
/// Core's last binding of the identity; a session Core refuses to
/// resume fails typed rather than starting fresh.
#[cfg(test)]
async fn rebuild_member_for_fresh_build(
    ctx: &IdentityFirstContext,
    identity: &AgentIdentity,
    expected_alias: Option<&str>,
    spec: crate::identity_first::DurableAgentSpec,
) -> Result<meerkat_core::types::SessionId, String> {
    use crate::identity_first::IdentityLifecycleState;
    let identity_rt = ctx.runtime.runtime();
    let state = identity_rt
        .status(identity)
        .await
        .map_err(|err| format!("status before rebuild: {err}"))?
        .state;
    if state == IdentityLifecycleState::Active {
        match expected_alias {
            Some(alias) => {
                identity_rt
                    .retire_member_alias_tracked(identity, alias)
                    .await
            }
            None => identity_rt.retire_tracked(identity).await,
        }
        .map_err(|err| format!("quiesce retire: {err}"))?;
    }
    // Adopt the current spec; the wake resumes Core's last binding of the
    // identity, the SAME durable session, through a fresh build.
    identity_rt
        .register(spec)
        .await
        .map_err(|err| format!("registration: {err}"))?;
    identity_rt
        .materialize_tracked(identity)
        .await
        .map_err(|err| format!("re-materialization: {err}"))?
        .map(|scope| scope.session_id().clone())
        .ok_or_else(|| {
            format!(
                "identity {} has no Core session to rebuild onto",
                identity.as_str()
            )
        })
}

/// `meta/bound_member_transcript`: one audited keep-last-N transcript
/// rewrite on a quiesced member session.
///
/// The conversation continues from the N most recent messages; everything
/// before the cut is dropped, the system prompt and detached job completion
/// entries included. `dropped_completion_entries` in the response counts the
/// completion entries that went with it.
pub(super) async fn handle_bound_member_transcript(
    mob: &MobEntryRef<'_>,
    ctx: &IdentityFirstContext,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let identity_rt = ctx.runtime.runtime();
    let Some(service) = ctx.transcript_edit_service.as_ref() else {
        return rpc_error(
            response_id,
            OPERATOR_VERB_UNAVAILABLE_CODE,
            "bound_member_transcript is not wired on this gateway: the concrete persistent \
             session service was not threaded into the RPC context (the erased MobSessionService \
             cannot reach SessionServiceTranscriptEditExt)"
                .to_string(),
        );
    };
    let keep_last = match optional_u64_param(params, "keep_last") {
        Ok(value) => value.map_or(DEFAULT_BOUND_KEEP_LAST, |parsed| parsed as usize),
        Err(message) => return rpc_error(response_id, -32602, message),
    };
    let note = match params.get("note") {
        None | Some(Value::Null) => None,
        Some(Value::String(note)) => Some(note.clone()),
        Some(_) => {
            return rpc_error(
                response_id,
                -32602,
                "note must be a string when provided".to_string(),
            );
        }
    };
    let target = match resolve_operator_target(mob, identity_rt, params, &response_id).await {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let identity = target.identity;

    let status = match identity_rt.status(&identity).await {
        Ok(status) => status,
        Err(err) => return identity_error_response(response_id, &err),
    };
    let Some(session_id) = status.session_id else {
        return rpc_error(
            response_id,
            -32000,
            format!(
                "identity {} has no current session to bound",
                identity.as_str()
            ),
        );
    };

    let messages = match service
        .read_history(
            &session_id,
            meerkat_core::service::SessionHistoryQuery {
                offset: 0,
                limit: None,
            },
        )
        .await
    {
        Ok(page) => page.messages,
        Err(err) => {
            return rpc_error(
                response_id,
                -32000,
                format!("bound_member_transcript failed to read the transcript: {err}"),
            );
        }
    };
    // Fresh head for the compare-and-swap: the rewrite is rejected if the
    // head advances between this read and the commit.
    let expected_parent_revision = match service
        .list_transcript_revisions(
            &session_id,
            meerkat_core::service::SessionTranscriptRevisionListQuery {
                limit: Some(0),
                offset: None,
            },
        )
        .await
    {
        Ok(list) => Some(list.head_revision),
        Err(SessionError::Unsupported(_)) => None,
        Err(err) => {
            return rpc_error(
                response_id,
                -32000,
                format!("bound_member_transcript failed to read the head revision: {err}"),
            );
        }
    };

    let cut = pair_safe_cut_index(&messages, keep_last);
    if cut == 0 {
        return rpc_result(
            response_id,
            serde_json::json!({
                "identity": identity.as_str(),
                "session_id": session_id.to_string(),
                "bounded": false,
                "removed": 0,
                "dropped_completion_entries": 0,
                "message_count": messages.len(),
            }),
        );
    }

    let dropped_completion_entries = completion_entries_before_cut(&messages, cut);
    let marker = Message::SystemNotice(SystemNoticeMessage::new(
        SystemNoticeKind::Generic,
        format!(
            "[operator] transcript bounded: {cut} earlier message(s) were removed by \
             bound_member_transcript; the conversation continues from the {} most recent \
             message(s).",
            messages.len() - cut
        ),
    ));
    let mut reason = meerkat_core::TranscriptRewriteReason::new("operator_bound_transcript");
    reason.note = Some(note.unwrap_or_else(|| {
        format!("meta-gateway operator verb bound_member_transcript keep_last={keep_last}")
    }));
    let request = meerkat_core::service::SessionTranscriptRewriteRequest {
        selection: meerkat_core::TranscriptRewriteSelection::MessageRange { start: 0, end: cut },
        replacement: vec![marker],
        reason,
        actor: Some("meta-gateway operator verb".to_string()),
        expected_parent_revision,
        running_behavior: meerkat_core::TranscriptEditRunningBehavior::default(),
    };
    match service
        .rewrite_session_transcript(&session_id, request)
        .await
    {
        Ok(result) => rpc_result(
            response_id,
            serde_json::json!({
                "identity": identity.as_str(),
                "session_id": result.session_id.to_string(),
                "bounded": true,
                "removed": cut,
                "dropped_completion_entries": dropped_completion_entries,
                "kept": messages.len() - cut,
                "message_count": result.message_count,
                "parent_revision": result.parent_revision,
                "revision": result.revision,
            }),
        ),
        Err(SessionError::Busy { id }) => rpc_error(
            response_id,
            OPERATOR_SESSION_BUSY_CODE,
            format!(
                "session {id} is live/running; transcript surgery only supports Reject while \
                 work is active - quiesce the member first (retire or park it), then retry"
            ),
        ),
        Err(err) => rpc_error(
            response_id,
            -32000,
            format!("bound_member_transcript rewrite failed: {err}"),
        ),
    }
}

/// `meta/prune_member_system_rows`: remove the ordinary System rows the host
/// names from the member's current session in one audited rewrite.
///
/// Params: `identity` (resolved through the operator gate, as for
/// `meta/bound_member_transcript`); `remove`, a list of
/// `{index, content_sha256}` rows, each a 0-based index in the member's
/// history read and `sha256:<64 lowercase hex>` over that row's content as
/// UTF-8 text; optional `retire_superseded_activation_bodies` (default
/// `false`), `expected_parent_revision` (an extra compare-and-swap; the
/// per-row digest is the main guard) and `note` (the audit note; the
/// commit's reason kind is always `system-row-prune`).
///
/// Result: `{identity, session_id, pruned, removed_rows, retired_bodies,
/// message_count, revision}`, with `parent_revision` when `pruned`; `pruned`
/// is `false` when the request names no row and there is no body to retire.
/// A running member answers `-32015` (retry when it is idle); a refused row
/// answers `-32602` with `data {kind: "system_row_prune_refused", index,
/// cause}`, and a stale `expected_parent_revision` `-32602` with `data
/// {kind: "transcript_revision_conflict", expected, actual}` (read the
/// history again), nothing written. Chaining calls on the returned
/// `revision` fails whenever a turn ran in between, so the digest is the
/// guard to rely on. A session Core holds answers as a held wake does
/// (`prune_member_system_rows_error`). A member placed on another host has
/// no session in this gateway's transcript service: it answers `-32000`, as
/// for `meta/bound_member_transcript`, since no operator verb has a typed
/// placed-member refusal yet; a typed answer waits for the member-host
/// bridge to carry the request. Every other failure is that catch-all
/// `-32000` too, its message naming the cause.
pub(super) async fn handle_prune_member_system_rows(
    mob: &MobEntryRef<'_>,
    ctx: &IdentityFirstContext,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let identity_rt = ctx.runtime.runtime();
    let Some(service) = ctx.transcript_edit_service.as_ref() else {
        return rpc_error(
            response_id,
            OPERATOR_VERB_UNAVAILABLE_CODE,
            "prune_member_system_rows is not wired on this gateway: the concrete persistent \
             session service was not threaded into the RPC context (the erased MobSessionService \
             cannot reach SessionServiceTranscriptEditExt)"
                .to_string(),
        );
    };
    let remove: Vec<meerkat_core::SystemRowRef> = match params.get("remove") {
        None | Some(Value::Null) => Vec::new(),
        Some(rows) => match serde_json::from_value(rows.clone()) {
            Ok(rows) => rows,
            Err(error) => {
                return rpc_error(
                    response_id,
                    -32602,
                    format!(
                        "remove must be a list of {{index, content_sha256}} rows, each a 0-based \
                         message index and sha256:<64 lowercase hex> over the row's content: \
                         {error}"
                    ),
                );
            }
        },
    };
    let retire_superseded_activation_bodies = match params
        .get("retire_superseded_activation_bodies")
    {
        None | Some(Value::Null) => false,
        Some(Value::Bool(retire)) => *retire,
        Some(_) => {
            return rpc_error(
                response_id,
                -32602,
                "retire_superseded_activation_bodies must be a boolean when provided".to_string(),
            );
        }
    };
    let expected_parent_revision = match params.get("expected_parent_revision") {
        None | Some(Value::Null) => None,
        Some(Value::String(revision)) => Some(revision.clone()),
        Some(_) => {
            return rpc_error(
                response_id,
                -32602,
                "expected_parent_revision must be a string when provided".to_string(),
            );
        }
    };
    let note = match params.get("note") {
        None | Some(Value::Null) => None,
        Some(Value::String(note)) => Some(note.clone()),
        Some(_) => {
            return rpc_error(
                response_id,
                -32602,
                "note must be a string when provided".to_string(),
            );
        }
    };
    let target = match resolve_operator_target(mob, identity_rt, params, &response_id).await {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let identity = target.identity;
    let status = match identity_rt.status(&identity).await {
        Ok(status) => status,
        Err(err) => return identity_error_response(response_id, &err),
    };
    let Some(session_id) = status.session_id else {
        return rpc_error(
            response_id,
            -32000,
            format!(
                "identity {} has no current session to prune",
                identity.as_str()
            ),
        );
    };
    let request =
        meerkat_core::service::SystemRowPruneRequest {
            remove,
            retire_superseded_activation_bodies,
            expected_parent_revision,
            note: Some(note.unwrap_or_else(|| {
                "meta-gateway operator verb prune_member_system_rows".to_string()
            })),
            actor: Some("meta-gateway operator verb".to_string()),
        };
    match service.prune_system_rows(&session_id, request).await {
        Ok(meerkat_core::service::SystemRowPruneResult::Pruned {
            session_id,
            parent_revision,
            revision,
            message_count,
            removed_rows,
            retired_bodies,
            ..
        }) => rpc_result(
            response_id,
            serde_json::json!({
                "identity": identity.as_str(),
                "session_id": session_id.to_string(),
                "pruned": true,
                "removed_rows": removed_rows,
                "retired_bodies": retired_bodies,
                "message_count": message_count,
                "parent_revision": parent_revision,
                "revision": revision,
            }),
        ),
        Ok(meerkat_core::service::SystemRowPruneResult::NothingToPrune {
            session_id,
            revision,
            message_count,
        }) => rpc_result(
            response_id,
            serde_json::json!({
                "identity": identity.as_str(),
                "session_id": session_id.to_string(),
                "pruned": false,
                "removed_rows": 0,
                "retired_bodies": 0,
                "message_count": message_count,
                "revision": revision,
            }),
        ),
        Err(err) => prune_member_system_rows_error(response_id, &identity, &session_id, err),
    }
}

/// The answer of `meta/prune_member_system_rows` when the transcript edit
/// door refuses or fails for the member `identity` on `session_id`.
///
/// Typed: a running member (`-32015`), a refused row and a stale
/// `expected_parent_revision` (`-32602` with their data), and a session Core
/// holds (the code and data Meta answers a held wake with). Every other
/// failure is the catch-all `-32000`, its message naming it: no current
/// session, an archived session, a malformed document.
fn prune_member_system_rows_error(
    response_id: Value,
    identity: &AgentIdentity,
    session_id: &meerkat_core::SessionId,
    err: SessionError,
) -> JsonRpcResponse {
    let (code, message, data) = if let SessionError::Busy { id } = &err {
        (
            OPERATOR_SESSION_BUSY_CODE,
            format!(
                "session {id} is running a turn; prune_member_system_rows refuses while work \
                 is active - retry when the member is idle"
            ),
            None,
        )
    } else if let Some((index, cause)) = err.system_row_prune_refusal() {
        (
            -32602,
            err.to_string(),
            Some(serde_json::json!({
                "kind": meerkat_core::SessionError::SYSTEM_ROW_PRUNE_REFUSED_KIND,
                "index": index,
                "cause": cause,
            })),
        )
    } else if let Some((expected, actual)) = err.transcript_revision_conflict_revisions() {
        (
            -32602,
            format!(
                "{err}; the transcript changed since that revision: read the member history \
                 again and retry"
            ),
            Some(serde_json::json!({
                "kind": meerkat_core::SessionError::TRANSCRIPT_REVISION_CONFLICT_KIND,
                "expected": expected,
                "actual": actual,
            })),
        )
    } else if let Some(hold) = err.durable_resume_hold() {
        // A session Core holds answers as a held wake does: the same kind,
        // code and data (`mob_member_session_resume_held`, or
        // `mob_member_session_repair_required` with its operator path), so a
        // host classifies it the same way.
        let held = crate::identity_first::IdentityRuntimeError::WakeHeld {
            identity: identity.clone(),
            session_id: session_id.clone(),
            hold: crate::identity_first::WakeHold::DurableResume(hold),
            detail: err.to_string(),
        };
        (
            crate::rpc::identity_error_code(&held),
            format!(
                "prune_member_system_rows: Core holds session {session_id} ({hold}); the session \
                 is kept and nothing was written"
            ),
            held.structured_data(),
        )
    } else {
        (
            -32000,
            format!("prune_member_system_rows failed: {err}"),
            None,
        )
    };
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message,
            data,
        }),
    }
}

/// The terminal class of a maintenance turn's exact input that is not its
/// completion on its own session, or None for that completion. Only that
/// completion proves the turn ran and is answered with a result: every
/// other outcome is answered as an error under its class, one a recovery
/// could not confirm (`outcome_unknown`) included, and no class retries or
/// redelivers the input. [`compaction_terminal_is_definite`] says which of
/// them restore the profile all the same.
fn compaction_terminal_class(
    outcome: &meerkat_runtime::CompletionOutcome,
    session_id: &meerkat_core::SessionId,
) -> Option<&'static str> {
    match outcome {
        meerkat_runtime::CompletionOutcome::Completed(result)
            if result.session_id == *session_id =>
        {
            None
        }
        meerkat_runtime::CompletionOutcome::Completed(_) => Some("wrong_session"),
        meerkat_runtime::CompletionOutcome::CompletedWithoutResult => {
            Some("completed_without_result")
        }
        meerkat_runtime::CompletionOutcome::CallbackPending { .. } => Some("callback_pending"),
        meerkat_runtime::CompletionOutcome::CallbackBatchPending { .. } => {
            Some("callback_batch_pending")
        }
        meerkat_runtime::CompletionOutcome::Cancelled => Some("cancelled"),
        meerkat_runtime::CompletionOutcome::Abandoned { .. } => Some("abandoned"),
        meerkat_runtime::CompletionOutcome::AbandonedWithError { .. } => {
            Some("abandoned_with_error")
        }
        meerkat_runtime::CompletionOutcome::CompletedWithFinalizationFailure { .. } => {
            Some("completed_with_finalization_failure")
        }
        meerkat_runtime::CompletionOutcome::RuntimeTerminated { .. } => Some("runtime_terminated"),
        meerkat_runtime::CompletionOutcome::OutcomeUnknown { .. } => Some("outcome_unknown"),
    }
}

/// Whether a maintenance turn's terminal proves its exact input ended for
/// good without completing: abandoned (with or without a typed failure of
/// its run), cancelled, or consumed with no result. Nothing of such an
/// input runs or runs again, so the member is rebuilt at its original
/// threshold before the failure is answered: the floor never outlives a
/// call whose turn is over. Every other terminal leaves that open (the
/// completion itself is answered as a result or, on another session, as
/// `wrong_session`; pending callbacks; a run that is not durably terminal;
/// a stopped runtime; an outcome a recovery could not confirm) and restores
/// nothing, since a rebuild could act under work that still runs or runs
/// again.
fn compaction_terminal_is_definite(outcome: &meerkat_runtime::CompletionOutcome) -> bool {
    match outcome {
        meerkat_runtime::CompletionOutcome::Abandoned { .. }
        | meerkat_runtime::CompletionOutcome::AbandonedWithError { .. }
        | meerkat_runtime::CompletionOutcome::Cancelled
        | meerkat_runtime::CompletionOutcome::CompletedWithoutResult => true,
        meerkat_runtime::CompletionOutcome::Completed(_)
        | meerkat_runtime::CompletionOutcome::CallbackPending { .. }
        | meerkat_runtime::CompletionOutcome::CallbackBatchPending { .. }
        | meerkat_runtime::CompletionOutcome::CompletedWithFinalizationFailure { .. }
        | meerkat_runtime::CompletionOutcome::RuntimeTerminated { .. }
        | meerkat_runtime::CompletionOutcome::OutcomeUnknown { .. } => false,
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    /// Only the exact input's own completion is answered with a result. An
    /// outcome a recovery could not confirm is refused under its own class,
    /// never as a success and never as a class that retries the input, and
    /// it restores nothing; a cancellation ended the input for good and
    /// restores the profile.
    #[test]
    fn an_unconfirmed_maintenance_outcome_refuses_the_rebuild() {
        let session_id = meerkat_core::SessionId::new();
        let unknown = meerkat_runtime::CompletionOutcome::OutcomeUnknown {
            run_id: meerkat_core::lifecycle::RunId::new(),
        };
        assert_eq!(
            (
                super::compaction_terminal_class(&unknown, &session_id),
                super::compaction_terminal_is_definite(&unknown),
            ),
            (Some("outcome_unknown"), false)
        );
        let cancelled = meerkat_runtime::CompletionOutcome::Cancelled;
        assert_eq!(
            (
                super::compaction_terminal_class(&cancelled, &session_id),
                super::compaction_terminal_is_definite(&cancelled),
            ),
            (Some("cancelled"), true)
        );
    }

    use super::*;
    use meerkat_core::types::{AssistantBlock, BlockAssistantMessage, ToolResult, UserMessage};

    fn user(text: &str) -> Message {
        Message::User(UserMessage::text(text))
    }

    fn tool_use_pair(id: &str) -> (Message, Message) {
        let assistant = Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::ToolUse {
                id: id.to_string(),
                name: "probe".to_string(),
                args: serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args"),
                meta: None,
            }],
            meerkat_core::types::StopReason::ToolUse,
        ));
        let results = Message::tool_results(vec![ToolResult {
            host_metadata: Default::default(),
            settlement_failures: Default::default(),
            tool_use_id: id.to_string(),
            content: vec![],
            is_error: false,
        }]);
        (assistant, results)
    }

    #[test]
    fn cut_keeps_whole_transcript_when_keep_last_covers_it() {
        let messages = vec![user("a"), user("b")];
        assert_eq!(pair_safe_cut_index(&messages, 2), 0);
        assert_eq!(pair_safe_cut_index(&messages, 10), 0);
    }

    /// A detached job's durable completion entry, exactly as meerkat's
    /// detached delivery builds it.
    fn completion_entry(job_id: &str) -> Message {
        Message::SystemNotice(
            meerkat_mob_mcp::detached_delivery::detached_completion_notice(
                "fork_off",
                job_id,
                meerkat_core::event::BackgroundJobTerminalStatus::Completed,
                &serde_json::json!({ "text": "done" }),
            )
            .expect("meerkat builds the completion notice"),
        )
    }

    fn mixed_completion_entry(job_id: &str) -> Message {
        let Message::SystemNotice(mut notice) = completion_entry(job_id) else {
            panic!("completion fixture must be a typed notice");
        };
        notice
            .blocks
            .push(meerkat_core::types::SystemNoticeBlock::BackgroundJob {
                job_id: "shell-refresh".to_string(),
                display_name: Some("shell".to_string()),
                status: meerkat_core::event::BackgroundJobTerminalStatus::Completed,
                detail: None,
                persisted: false,
            });
        Message::SystemNotice(notice)
    }

    #[test]
    fn dropped_completion_entries_count_a_mixed_notice_once() {
        let Message::SystemNotice(mixed) = mixed_completion_entry("job-a") else {
            panic!("mixed fixture must be a typed notice");
        };
        let refresh = Message::SystemNotice(SystemNoticeMessage::with_blocks(
            SystemNoticeKind::BackgroundJob,
            None,
            vec![mixed.blocks[1].clone()],
        ));
        let mut multiple_completions = mixed.clone();
        let Message::SystemNotice(second) = completion_entry("job-b") else {
            panic!("completion fixture must be a typed notice");
        };
        multiple_completions.blocks.extend(second.blocks);
        let messages = vec![
            Message::SystemNotice(mixed),
            refresh,
            Message::SystemNotice(SystemNoticeMessage::new(
                SystemNoticeKind::Generic,
                "Background fork_off job job-x finished (completed)",
            )),
            Message::SystemNotice(multiple_completions),
            user("tail"),
        ];
        let keep_mixed = pair_safe_cut_index(&messages, 2);
        assert_eq!(keep_mixed, 3);
        assert_eq!(completion_entries_before_cut(&messages, keep_mixed), 1);
        let drop_mixed = pair_safe_cut_index(&messages, 1);
        assert_eq!(drop_mixed, 4);
        assert_eq!(completion_entries_before_cut(&messages, drop_mixed), 2);
        assert_eq!(completion_entries_before_cut(&messages, 0), 0);
    }

    /// Only completion entries before the cut count; ones in the kept window
    /// and ordinary notices do not.
    #[test]
    fn dropped_completion_entries_count_only_rows_before_the_cut() {
        let messages = vec![
            completion_entry("job-a"),
            user("a"),
            Message::SystemNotice(SystemNoticeMessage::new(
                SystemNoticeKind::Generic,
                "Background fork_off job job-x finished",
            )),
            completion_entry("job-b"),
            user("b"),
            completion_entry("job-c"),
            user("tail"),
        ];
        let cut = pair_safe_cut_index(&messages, 3);
        assert_eq!(cut, 4);
        assert_eq!(completion_entries_before_cut(&messages, cut), 2);
        assert_eq!(completion_entries_before_cut(&messages, 0), 0);
        assert_eq!(completion_entries_before_cut(&messages, messages.len()), 3);
    }

    #[test]
    fn cut_lands_on_plain_message_boundary() {
        let messages = vec![user("a"), user("b"), user("c"), user("d")];
        assert_eq!(pair_safe_cut_index(&messages, 2), 2);
    }

    /// The naive cut would land ON the tool_results (index 2), orphaning it
    /// from its assistant tool-use message at index 1. The pair-safe cut must
    /// walk back to include the whole pair.
    #[test]
    fn cut_never_orphans_tool_results_from_their_assistant_message() {
        let (assistant, results) = tool_use_pair("call-1");
        let messages = vec![user("a"), assistant, results, user("tail")];
        assert_eq!(pair_safe_cut_index(&messages, 2), 1);
    }

    #[test]
    fn cut_after_tool_pair_is_untouched() {
        let (assistant, results) = tool_use_pair("call-1");
        let messages = vec![user("a"), assistant, results, user("tail")];
        // keep_last = 1 cuts [0, 3): the pair is entirely inside the cut.
        assert_eq!(pair_safe_cut_index(&messages, 1), 3);
    }

    #[test]
    fn cut_walks_back_to_zero_when_transcript_leads_with_pairs() {
        let (assistant, results) = tool_use_pair("call-1");
        let messages = vec![assistant, results, user("tail")];
        // Naive cut = 1 lands on the results; walking back reaches 0.
        assert_eq!(pair_safe_cut_index(&messages, 2), 0);
    }

    use crate::identity_first::{
        AgentAddressability, DurabilityPolicy, DurableAgentSpec, IdentityRuntime,
        IdentityRuntimeConfig, LocalContinuityStore, LocalLeaseProvider, MobSessionBridge,
        RosterContext, RosterError, RosterProvider,
    };
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn worker_spec(identity: &AgentIdentity) -> DurableAgentSpec {
        DurableAgentSpec {
            identity: identity.clone(),
            profile: meerkat_mob::ProfileName::from("worker"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: std::collections::BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        }
    }

    struct EmptyRoster;

    #[async_trait]
    impl RosterProvider for EmptyRoster {
        async fn roster(
            &self,
            _context: &RosterContext,
        ) -> Result<Vec<DurableAgentSpec>, RosterError> {
            Ok(Vec::new())
        }
    }

    /// Scripted LLM double reporting REAL input-token usage (zero usage
    /// silently disarms the compaction input trigger) with an optional gate
    /// that holds a turn in flight so the Busy refusal is deterministic.
    struct GatedUsageLlmClient {
        input_tokens: u64,
        gate_armed: Arc<AtomicBool>,
        in_call: Arc<AtomicBool>,
        /// Fired (one stored permit) when a gated call parks at the gate: a
        /// typed "the turn is mid-LLM-call" signal for tests that need it.
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        maintenance_only: Arc<AtomicBool>,
        fail_maintenance: Arc<AtomicBool>,
        /// The compaction summary requests served so far.
        summary_requests: Arc<std::sync::atomic::AtomicUsize>,
        /// Fail, for good, the request that follows each compaction summary:
        /// the turn a compaction ran in ends in a terminal provider failure
        /// with the compaction's rewrite already committed. It stands in for
        /// Core's refusal of a request a compaction left no smaller, which
        /// needs a client that reports each request's exact size; Meta's
        /// wrappers of a mob-wide default client do not pass that on.
        fail_after_compaction: Arc<AtomicBool>,
        /// A compaction summary was served and the request after it is owed
        /// its failure.
        failure_owed: AtomicBool,
    }

    /// The failure [`GatedUsageLlmClient`] ends the request after a
    /// compaction with.
    const REQUEST_AFTER_COMPACTION_FAILURE: &str =
        "scripted: the request after the compaction is no smaller";

    impl meerkat_client::LlmClient for GatedUsageLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }
        fn stream<'a>(
            &'a self,
            request: &'a meerkat_client::LlmRequest,
        ) -> std::pin::Pin<
            Box<
                dyn futures::Stream<
                        Item = Result<meerkat_client::LlmEvent, meerkat_client::LlmError>,
                    > + Send
                    + 'a,
            >,
        > {
            use futures::StreamExt;
            let maintenance = serde_json::to_string(&request.messages)
                .expect("test request")
                .contains("[meta-gateway operator verb compact_member]");
            let gate_armed = self.gate_armed.load(Ordering::SeqCst)
                && (!self.maintenance_only.load(Ordering::SeqCst) || maintenance);
            let fail = maintenance && self.fail_maintenance.load(Ordering::SeqCst);
            // A compaction's summary request ends with the compactor's
            // prompt.
            let summary_request = request.messages.last().is_some_and(|prompt| {
                serde_json::to_string(prompt)
                    .expect("test request")
                    .contains("You are performing a CONTEXT COMPACTION")
            });
            let fail_after_compaction = if summary_request {
                self.summary_requests.fetch_add(1, Ordering::SeqCst);
                if self.fail_after_compaction.load(Ordering::SeqCst) {
                    self.failure_owed.store(true, Ordering::SeqCst);
                }
                false
            } else {
                self.failure_owed.swap(false, Ordering::SeqCst)
            };
            let in_call = Arc::clone(&self.in_call);
            let entered = Arc::clone(&self.entered);
            let release = Arc::clone(&self.release);
            let input_tokens = self.input_tokens;
            Box::pin(
                futures::stream::once(async move {
                    if gate_armed {
                        // Register for the release BEFORE announcing entry, so
                        // a release sent right after `entered` cannot be lost.
                        let released = release.notified();
                        tokio::pin!(released);
                        released.as_mut().enable();
                        in_call.store(true, Ordering::SeqCst);
                        entered.notify_one();
                        released.await;
                    }
                    in_call.store(false, Ordering::SeqCst);
                    if fail || fail_after_compaction {
                        return futures::stream::iter(vec![Err(
                            meerkat_client::LlmError::InvalidRequest {
                                message: if fail {
                                    "injected terminal maintenance failure".to_string()
                                } else {
                                    REQUEST_AFTER_COMPACTION_FAILURE.to_string()
                                },
                            },
                        )]);
                    }
                    let [usage, done] =
                        crate::mob_handle_runtime::test_llm_usage::usage_then_done_with(
                            request,
                            meerkat_core::Provider::OpenAI,
                            meerkat_core::types::Usage {
                                input_tokens,
                                ..Default::default()
                            },
                            meerkat_core::types::StopReason::EndTurn,
                        );
                    futures::stream::iter(vec![
                        Ok(meerkat_client::LlmEvent::TextDelta {
                            delta: "ack".to_string(),
                            meta: None,
                        }),
                        Ok(usage),
                        Ok(done),
                    ])
                })
                .flatten(),
            )
        }
        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::OpenAI
        }
        fn health_check<'life0, 'async_trait>(
            &'life0 self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), meerkat_client::LlmError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async { Ok(()) })
        }
    }

    struct OperatorVerbHarness {
        _temp_dir: tempfile::TempDir,
        runtime: crate::UnifiedRuntime,
        concrete: Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>>,
        adapter: Arc<meerkat_runtime::MeerkatMachine>,
        identity_runtime: Arc<IdentityRuntime>,
        floors: Arc<crate::identity_first::CompactionFloorRegistry>,
        identity: AgentIdentity,
        member_alias: String,
        gate_armed: Arc<AtomicBool>,
        in_call: Arc<AtomicBool>,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        maintenance_only: Arc<AtomicBool>,
        fail_maintenance: Arc<AtomicBool>,
        summary_requests: Arc<std::sync::atomic::AtomicUsize>,
        fail_after_compaction: Arc<AtomicBool>,
    }

    impl OperatorVerbHarness {
        fn identity_ctx(&self) -> IdentityFirstContext {
            IdentityFirstContext {
                runtime: crate::identity_first::PublicIdentityRuntime::new(
                    Arc::clone(&self.identity_runtime),
                    self.runtime.mob_runtime().clone(),
                ),
                roster_provider: Arc::new(EmptyRoster),
                topology_provider: None,
                customizer: None,
                agent_memory_provider: None,
                mob_definition: Some(self.runtime.mob_handle().definition().clone()),
                transcript_edit_service: Some(Arc::clone(&self.concrete) as _),
                compaction_floors: Some(Arc::clone(&self.floors)),
            }
        }

        /// Drive one member turn to completion through the identity runtime.
        /// Stop the mob the way production teardown does. A member that is
        /// still runtime-attached (mid-kickoff after a restore, or a turn
        /// admitted a moment ago) refuses a raw `MobHandle::stop` with
        /// `Runtime not ready: attached`; the unified runtime waits that
        /// readiness window out and degrades it to a typed outcome instead of
        /// failing teardown. Every other refusal still fails the test.
        async fn teardown(&self) {
            match self.runtime.stop_mob_for_teardown().await {
                crate::unified_runtime::MobStopOutcome::Stopped
                | crate::unified_runtime::MobStopOutcome::ProceededWithoutInterrupt { .. } => {}
                crate::unified_runtime::MobStopOutcome::Failed(error) => {
                    panic!("mob teardown failed: {error}");
                }
            }
        }

        async fn run_turn(&self, text: String) {
            let admission = self
                .identity_runtime
                .send_admission_tracked(
                    &self.identity,
                    None,
                    &meerkat_core::ContentInput::Text(text),
                    meerkat_core::types::HandlingMode::Queue,
                    None,
                )
                .await
                .expect("seed turn admitted");
            self.identity_runtime
                .wait_for_completion(
                    &self.identity,
                    admission.completion_baseline,
                    Duration::from_secs(30),
                )
                .await
                .expect("seed turn completed");
        }

        /// Observe the exact probe's finalized receipt before tearing down the
        /// runtime; a session-wide completion cursor can precede finalization.
        async fn run_exact_probe(&self, text: &str) {
            let session = self
                .identity_runtime
                .status(&self.identity)
                .await
                .expect("probe identity")
                .session_id
                .expect("probe session");
            match self.exact_turn_outcome(text).await {
                meerkat_runtime::CompletionOutcome::Completed(result) => {
                    assert_eq!(result.session_id, session);
                }
                other => panic!("probe did not complete successfully: {other:?}"),
            }
        }

        /// Run one turn on `text` and answer how its exact input ended, read
        /// from the input's finalized receipt.
        async fn exact_turn_outcome(&self, text: &str) -> meerkat_runtime::CompletionOutcome {
            let admitted = self.admit_exact_turn(text).await;
            self.exact_outcome(&admitted).await
        }

        /// Admit one turn on `text` and name its input (its session and its
        /// idempotency key), so that how that exact input ended can be read
        /// later ([`Self::exact_outcome`]).
        async fn admit_exact_turn(&self, text: &str) -> (meerkat_core::SessionId, String) {
            let session = self
                .identity_runtime
                .status(&self.identity)
                .await
                .expect("probe identity")
                .session_id
                .expect("probe session");
            let correlation = meerkat_core::SessionId::new().to_string();
            let key = format!("operator-probe:{correlation}");
            self.identity_runtime
                .dispatch_admission_tracked(
                    &self.identity,
                    None,
                    &crate::identity_first::DispatchInput::system(text)
                        .with_correlation(correlation)
                        .with_idempotency(&key),
                )
                .await
                .expect("exact probe admitted");
            (session, key)
        }

        /// How the input [`Self::admit_exact_turn`] named ended, read from
        /// its finalized receipt.
        async fn exact_outcome(
            &self,
            (session, key): &(meerkat_core::SessionId, String),
        ) -> meerkat_runtime::CompletionOutcome {
            use meerkat_runtime::SessionServiceRuntimeExt;
            let owner = meerkat_mob::MobSessionService::acquire_runtime_adapter(
                self.concrete.as_ref(),
                None,
            )
            .expect("acquire the operator fixture runtime owner")
            .expect("persistent completion owner");
            tokio::time::timeout(Duration::from_secs(30), async {
                let mut input_id = None;
                loop {
                    if input_id.is_none() {
                        input_id = owner
                            .input_state_by_idempotency_key(session, key)
                            .await
                            .expect("probe input read")
                            .map(|state| state.state.input_id);
                    }
                    if let Some(id) = &input_id
                        && let Some(outcome) = owner
                            .input_terminal_completion(session, id)
                            .await
                            .expect("probe terminal read")
                    {
                        break outcome;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("exact probe finalizes within backstop")
        }

        /// The auto-compact threshold the member's own seat carries: the
        /// profile override Core journals with the member's incarnation
        /// (`MemberSpawned`), replays into its roster entry at a restart and
        /// lowers into every build of the member. `None` when the member
        /// follows its role's profile, as it does outside a compaction call.
        async fn seat_threshold(&self) -> Option<u64> {
            let member_id = meerkat_mob::AgentIdentity::from(
                crate::member_comms_id::mob_member_id_str(self.identity.as_str()).into_owned(),
            );
            self.runtime
                .mob_handle()
                .get_member(&member_id)
                .await
                .expect("read member")
                .expect("member present")
                .effective_profile_override
                .and_then(|profile| profile.auto_compact_threshold)
                .map(NonZeroU64::get)
        }

        async fn transcript_facts(&self) -> (usize, Option<String>) {
            let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
                Arc::clone(&self.concrete) as _;
            let session_id = self
                .identity_runtime
                .status(&self.identity)
                .await
                .expect("identity status")
                .session_id
                .expect("identity session");
            let (count, _head, last_reason) = read_transcript_facts(&service, &session_id)
                .await
                .expect("transcript facts");
            (count, last_reason)
        }

        /// `transcript_facts` count, read off a transcript that has stopped
        /// moving. Use this for any count a later assertion is COMPARED
        /// AGAINST: a baseline snapshotted mid-write drifts upward on its own,
        /// and then a "did it grow" check passes without the growth it names.
        async fn settled_transcript_count(&self) -> usize {
            let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
                Arc::clone(&self.concrete) as _;
            let session_id = self
                .identity_runtime
                .status(&self.identity)
                .await
                .expect("identity status")
                .session_id
                .expect("identity session");
            settled_transcript_len(&service, &session_id).await
        }

        /// Wait until the turn `run_turn` ran on `text` is durable end to
        /// end ([`wait_for_durable_turn`]): its input row is in the durable
        /// transcript and the transcript ends on its assistant row.
        /// `run_turn` returns on the identity's completion cursor, which
        /// leads the durable transcript, so a count that is asserted right
        /// after it names the turn it counts first. The turn is named by
        /// `text` without its surrounding whitespace: the durable row of a
        /// queued input keeps its text trimmed, so a text that ends with a
        /// space is never found whole.
        async fn wait_for_durable_turn(&self, text: &str) {
            let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
                Arc::clone(&self.concrete) as _;
            let session_id = self
                .identity_runtime
                .status(&self.identity)
                .await
                .expect("identity status")
                .session_id
                .expect("identity session");
            wait_for_durable_turn(&service, &session_id, text.trim()).await;
        }

        /// Wait until the maintenance turn of a `meta/compact_member` call
        /// that compacted is durable end to end. That turn has no input row
        /// to name: its compaction folds the conversation, the turn's own
        /// input included, into the summary row. What names it is that
        /// summary row with the turn's reply as the one row after it, last
        /// in the transcript. A compaction that kept rows after its summary
        /// never satisfies this, so the wait fails by name where a count
        /// would read short.
        async fn wait_for_durable_maintenance_turn(&self) {
            let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
                Arc::clone(&self.concrete) as _;
            let session_id = self
                .identity_runtime
                .status(&self.identity)
                .await
                .expect("identity status")
                .session_id
                .expect("identity session");
            crate::test_wait::poll_until(
                "the maintenance turn is durable (its compaction's summary row, then its reply, \
                 last)",
                crate::test_wait::STRUCTURAL_BACKSTOP,
                async || {
                    let page = service
                        .read_history(
                            &session_id,
                            meerkat_core::service::SessionHistoryQuery {
                                offset: 0,
                                limit: None,
                            },
                        )
                        .await
                        .expect("read durable transcript");
                    matches!(
                        page.messages.as_slice(),
                        [.., Message::User(summary), Message::BlockAssistant(_)]
                            if summary.content.iter().any(|block| matches!(
                                block,
                                meerkat_core::types::ContentBlock::Text { text }
                                    if text.starts_with(COMPACTED_SUMMARY)
                            ))
                    )
                },
            )
            .await;
        }

        /// Wait (bounded) until the runtime holds no work for the identity's
        /// session: no accepted input queued, held or running, and no run it
        /// records as current. A retire is Core's release, which goes ahead
        /// only then and refuses retryably before. The runtime records a
        /// run's end after the identity's completion cursor moves (what
        /// `run_turn` waits for) and after the run's input reaches its
        /// terminal, so neither of those is the end of the run.
        async fn wait_for_runtime_settled(&self, what: &str) {
            let session_id = self
                .identity_runtime
                .status(&self.identity)
                .await
                .expect("identity status")
                .session_id
                .expect("identity session");
            let started = std::time::Instant::now();
            let deadline = started + Duration::from_secs(30);
            let mut first_busy = None;
            loop {
                let active_inputs = self.adapter.session_has_active_inputs(&session_id).await;
                let current_run = self.adapter.current_run(&session_id).await;
                if !active_inputs && current_run.is_none() {
                    break;
                }
                if first_busy.is_none() {
                    first_busy = Some((active_inputs, current_run.clone()));
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out waiting for the runtime to settle {what}; last read of session \
                     {session_id}: active inputs {active_inputs}, current run {current_run:?}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if let Some((active_inputs, current_run)) = first_busy {
                eprintln!(
                    "the runtime settled {what} after {:?}; first read of session \
                     {session_id}: active inputs {active_inputs}, current run {current_run:?}",
                    started.elapsed()
                );
            }
        }
    }

    /// How the row a compaction's rewrite leaves in the durable transcript
    /// begins: the summary that stands for what the rewrite folded.
    const COMPACTED_SUMMARY: &str = "[Context compacted]";

    /// The work text of the exact-input test's maintenance work, which names
    /// its turn in the durable transcript.
    const EXACT_INPUT_WORK: &str = "exact input compaction maintenance";

    /// Message count on the DURABLE session surface - the one the operator
    /// verbs read, which is not the same clock as the identity's completion
    /// cursor.
    async fn transcript_len(
        service: &Arc<dyn crate::memory::hygienist::TranscriptEditSessionService>,
        session_id: &meerkat_core::types::SessionId,
    ) -> usize {
        service
            .read_history(
                session_id,
                meerkat_core::service::SessionHistoryQuery {
                    offset: 0,
                    limit: None,
                },
            )
            .await
            .expect("read durable transcript")
            .messages
            .len()
    }

    /// Wait until a turn seeded with `user_text` is durable end to end: its
    /// input row (user row or queue-mode system notice) is in the durable
    /// transcript and the transcript ends on an assistant row. A turn's completion cursor advances before the turn's
    /// rows are durable in the session store, and under full-suite contention
    /// that lag exceeded the stability window `settled_transcript_len` uses
    /// (the seed turn's two rows landed after three stable 100 ms reads, so
    /// the fixture seeded below them and every derived index was off by two).
    /// Naming the rows that must exist turns the wait into a real condition.
    async fn wait_for_durable_turn(
        service: &Arc<dyn crate::memory::hygienist::TranscriptEditSessionService>,
        session_id: &meerkat_core::types::SessionId,
        user_text: &str,
    ) {
        crate::test_wait::poll_until(
            &format!("turn {user_text:?} is durable (user row present, assistant row last)"),
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || {
                let page = service
                    .read_history(
                        session_id,
                        meerkat_core::service::SessionHistoryQuery {
                            offset: 0,
                            limit: None,
                        },
                    )
                    .await
                    .expect("read durable transcript");
                // Queue-mode text through the identity runtime lands as a
                // system notice row; a direct user turn lands as a user row.
                // Either is the turn's input row.
                let has_input = page.messages.iter().any(|message| match message {
                    Message::User(user) => user.content.iter().any(|block| {
                        matches!(block, meerkat_core::types::ContentBlock::Text { text } if text == user_text)
                    }),
                    Message::SystemNotice(notice) => notice
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains(user_text)),
                    _ => false,
                });
                has_input && matches!(page.messages.last(), Some(Message::BlockAssistant(_)))
            },
        )
        .await;
    }

    /// [`transcript_len`], but only once the durable transcript has stopped
    /// moving.
    ///
    /// A turn's completion cursor advances before the turn's rows are all
    /// durable, so a length read immediately after `run_turn` is a RACING
    /// READ. Any index computed from it is stale the moment a trailing row
    /// lands, which does not happen on an idle box and does happen under
    /// full-suite contention. Requiring the length to repeat across
    /// consecutive observations is what makes it usable as an index.
    ///
    /// The ceiling is a backstop, not a measurement: the transcript settles in
    /// milliseconds when anything is working.
    async fn settled_transcript_len(
        service: &Arc<dyn crate::memory::hygienist::TranscriptEditSessionService>,
        session_id: &meerkat_core::types::SessionId,
    ) -> usize {
        const REQUIRED_STABLE_OBSERVATIONS: usize = 3;
        let deadline = std::time::Instant::now() + Duration::from_mins(1);
        let mut settled = transcript_len(service, session_id).await;
        let mut stable = 1;
        while stable < REQUIRED_STABLE_OBSERVATIONS {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let observed = transcript_len(service, session_id).await;
            if observed == settled {
                stable += 1;
            } else {
                settled = observed;
                stable = 1;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "durable transcript never settled: still growing (last observed {observed} \
                 messages), so no index derived from it can be trusted"
            );
        }
        settled
    }

    /// Full production wiring in one process: a concrete
    /// `PersistentSessionService` backing the mob, an identity-first member
    /// bridged by the production `MobSessionBridge`, and the bridge's own
    /// compaction-floor registry shared into the RPC context - exactly the
    /// rpc_gateway composition, minus the stdio callback bridge.
    async fn operator_verb_harness(member: &str, mob_id: &str) -> OperatorVerbHarness {
        operator_verb_harness_with_fork_policy(
            member,
            mob_id,
            meerkat_core::ForkInstructionPolicy::default(),
        )
        .await
    }

    /// [`operator_verb_harness`] with the host's fork instruction policy for
    /// the mob's member forks.
    async fn operator_verb_harness_with_fork_policy(
        member: &str,
        mob_id: &str,
        fork_instruction_policy: meerkat_core::ForkInstructionPolicy,
    ) -> OperatorVerbHarness {
        operator_verb_harness_built(member, mob_id, fork_instruction_policy, false).await
    }

    /// [`operator_verb_harness`] for an identity whose record is its row in
    /// the mob's identity store: Core creates it, and the identity runtime
    /// registers it from that row.
    async fn operator_verb_harness_of_a_row(member: &str, mob_id: &str) -> OperatorVerbHarness {
        operator_verb_harness_built(
            member,
            mob_id,
            meerkat_core::ForkInstructionPolicy::default(),
            true,
        )
        .await
    }

    async fn operator_verb_harness_built(
        member: &str,
        mob_id: &str,
        fork_instruction_policy: meerkat_core::ForkInstructionPolicy,
        record_is_its_row: bool,
    ) -> OperatorVerbHarness {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let state = temp_dir.path().join("state");
        std::fs::create_dir_all(&state).expect("state dir");
        let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(
            meerkat_store::SqliteSessionStore::open(state.join("sessions.db"))
                .expect("session store"),
        );
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new(state.join("runtime.sqlite"))
                .expect("runtime store"),
        );
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let factory = meerkat::AgentFactory::new(&state).comms(true);
        let mut inner_builder =
            meerkat::FactoryAgentBuilder::new(factory, meerkat::Config::default());
        inner_builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
            session_store.clone(),
        )));
        inner_builder.default_blob_store = Some(blob_store.clone());
        let adapter = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent(
                Arc::clone(&runtime_store),
                Arc::clone(&blob_store),
            )
            .expect("runtime owner"),
        );
        let concrete = Arc::new(
            meerkat_session::PersistentSessionService::new(
                inner_builder,
                16,
                session_store.clone(),
                runtime_store,
                blob_store,
            )
            .with_canonical_runtime_adapter(adapter.clone()),
        );

        let gate_armed = Arc::new(AtomicBool::new(false));
        let in_call = Arc::new(AtomicBool::new(false));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let maintenance_only = Arc::new(AtomicBool::new(false));
        let fail_maintenance = Arc::new(AtomicBool::new(false));
        let summary_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fail_after_compaction = Arc::new(AtomicBool::new(false));
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"

[profiles.worker.tools]
comms = true
"#
        ))
        .expect("mob definition");
        let mut mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            concrete.clone(),
        )
        .with_session_runtime_adapter(Arc::clone(&adapter))
        .expect("acquire the fixture session runtime owner")
        .with_fork_instruction_policy(fork_instruction_policy)
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(GatedUsageLlmClient {
                input_tokens: 5_000,
                gate_armed: Arc::clone(&gate_armed),
                in_call: Arc::clone(&in_call),
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
                maintenance_only: Arc::clone(&maintenance_only),
                fail_maintenance: Arc::clone(&fail_maintenance),
                summary_requests: Arc::clone(&summary_requests),
                fail_after_compaction: Arc::clone(&fail_after_compaction),
                failure_owed: AtomicBool::new(false),
            })),
        });
        mob_spec.committed_boundary_recoverer = Some(concrete.clone());
        let mut runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: mob_id.to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            Duration::from_secs(5),
        )
        .await
        .expect("bootstrap unified runtime");
        // The host completes the runtime's bootstrap: an agent created at
        // run time is built only after that.
        runtime
            .activate_without_identity_context()
            .await
            .expect("complete the runtime's bootstrap");
        let handle = runtime.mob_handle();

        // Identity-first member: the roster id is the mk--encoded generated
        // runtime alias, the shape downstream app fleets address. The
        // `agent_identity` label is what the identity health monitor uses to
        // map this member's RunCompleted events onto the durable identity's
        // completion cursor.
        // `member` is the DURABLE identity now, not a generated `rt:{id}:{gen}`
        // alias: the roster identity is the durable identity's comms-safe
        // encoding, and AgentRuntimeId is incarnation detail. This used to
        // receive an alias and derive the durable identity back out of it.
        let roster_id = crate::member_comms_id::mob_member_id_str(member).into_owned();
        let roster_identity = meerkat_mob::ids::AgentIdentity::from(roster_id.clone());
        let durable_identity = crate::identity_first::AgentIdentity::parse(member)
            .expect("member argument must be a durable identity");
        let mut member_labels = std::collections::BTreeMap::new();
        member_labels.insert(
            "agent_identity".to_string(),
            durable_identity.as_str().to_string(),
        );
        if record_is_its_row {
            let created = handle
                .create_store_owned_identities(
                    meerkat_mob::StoreOwnedIdentityCreate::new(
                        meerkat_mob::IdentityOperation::new(
                            "create-the-row",
                            meerkat_core::approval::decision::Sha256Digest::of(b"create-the-row")
                                .as_str(),
                        ),
                        meerkat_mob::IdentityChangeRequesterInput::host("console"),
                        vec![meerkat_mob::CreatedIdentityRequest::new(
                            meerkat_mob::CreatedIdentitySpec::new(roster_id.as_str(), "worker"),
                        )],
                    ),
                    meerkat_mob::IdentityChangeConsentInput::Policy(
                        meerkat_mob::IdentityPolicyOutcome::Allow,
                    ),
                )
                .await
                .expect("Core creates the identity");
            assert!(
                matches!(
                    created.change,
                    meerkat_mob::IdentityChangeOutcome::Committed { .. }
                ),
                "{:?}",
                created.change
            );
        } else {
            handle
                .ensure_member(
                    meerkat_mob::SpawnMemberSpec::new(
                        meerkat_mob::ProfileName::from("worker"),
                        roster_identity.clone(),
                    )
                    .with_labels(member_labels),
                )
                .await
                .expect("spawn identity-first member");
            handle
                .wait_for_members_kickoff_complete(
                    std::slice::from_ref(&roster_identity),
                    // A settle bound only: the assertions below check state, not elapsed time.
                    Some(Duration::from_secs(30)),
                )
                .await
                .expect("member kickoff settled");
        }
        // Durable identity authority over that member, bridged by the
        // production MobSessionBridge (the gateway wiring). Core's journal
        // binds the member spawned above; the identity runtime reads its
        // status, runtime id and session from there.
        let public_member_alias =
            crate::member_comms_id::runtime_alias_str(&roster_id).into_owned();
        let identity = durable_identity;
        let continuity_store =
            Arc::new(LocalContinuityStore::in_memory().expect("continuity store"));
        let lease_provider = Arc::new(LocalLeaseProvider::new());
        let bridge = MobSessionBridge::with_session_service(handle.clone(), concrete.clone());
        let floors = bridge.compaction_floors();
        // The runtime holds the verb's registry, as a gateway's composition
        // hands it: its delivery door reads it.
        let identity_runtime = Arc::new(
            IdentityRuntime::new(IdentityRuntimeConfig {
                continuity_store,
                lease_provider,
                runtime_instance_id: "operator-verb-test".to_string(),
                has_runtime_store: true,
                durability_policy: DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(bridge)),
                default_timeout: None,
            })
            .with_compaction_floors(Arc::clone(&floors)),
        );
        if record_is_its_row {
            assert!(
                identity_runtime
                    .register_from_row(&identity)
                    .await
                    .expect("the identity's row reads"),
                "the identity registers from its row"
            );
        } else {
            identity_runtime
                .register(worker_spec(&identity))
                .await
                .expect("the identity registers");
        }

        // Install the identity authority on the unified runtime so its
        // identity health monitor drives the completion cursor from member
        // RunCompleted events (`wait_for_completion` moves on nothing else).
        runtime.attach_identity_first_context(Arc::new(
            crate::identity_first::IdentityFirstRuntimeContext::new(
                Arc::clone(&identity_runtime),
                Arc::new(EmptyRoster),
                None,
                None,
                Some(handle.definition().clone()),
            ),
        ));

        OperatorVerbHarness {
            _temp_dir: temp_dir,
            runtime,
            concrete,
            adapter,
            identity_runtime,
            floors,
            identity,
            member_alias: public_member_alias,
            gate_armed,
            in_call,
            entered,
            release,
            maintenance_only,
            fail_maintenance,
            summary_requests,
            fail_after_compaction,
        }
    }

    async fn rpc(harness: &OperatorVerbHarness, method: &str, params: Value) -> Value {
        let ctx = harness.identity_ctx();
        let raw = handle_unified_rpc_json(
            &harness.runtime,
            &serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": method,
                "params": params,
            })
            .to_string(),
            Duration::from_mins(1),
            None,
            Some(&ctx),
        )
        .await;
        serde_json::from_str(&raw).expect("json-rpc response")
    }

    /// End-to-end `meta/compact_member`: seed a member transcript past the
    /// floor, invoke the verb, and require (a) a compaction-semantic rewrite
    /// landed (messages_after < messages_before), (b) the floor registry is
    /// disarmed afterwards, and (c) the restored build does NOT keep
    /// compacting (the compact-every-turn hazard the restore step exists to
    /// prevent).
    ///
    /// What this proves with the scripted keyless LLM double: the full arm ->
    /// respawn -> forced pre-LLM compaction -> disarm -> restore-respawn loop
    /// over the production bridge/service wiring, with the double reporting
    /// real input-token usage (5k > the 256-token floor) so the provider
    /// input trigger fires exactly as it would in production. It does NOT
    /// prove real-model summary quality.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_forces_one_compaction_and_restores_the_profile() {
        let harness = operator_verb_harness("worker:main", "operator-compact-verb").await;

        // Seed past both the floor and the recent-turn budget (4 turns) so
        // compaction has an older region to summarize away.
        let fat = "seeded transcript ballast ".repeat(160);
        let mut last_seed = String::new();
        for turn in 0..8 {
            last_seed = format!("turn {turn}: {fat}");
            harness.run_turn(last_seed.clone()).await;
        }
        // A LOWER BOUND on a durable surface that lags the completion cursor
        // `run_turn` returns on. A count that stands still for a moment is
        // not the whole seed: the last turn's rows can still be landing, and
        // the count then reads short for a transcript that is not short. The
        // last seeded turn is waited for by name, and the count is taken
        // after it.
        harness.wait_for_durable_turn(&last_seed).await;
        let messages_before = harness.settled_transcript_count().await;
        assert!(
            messages_before >= 16,
            "seed must materialize a fat transcript, got {messages_before}"
        );

        let response = rpc(
            &harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias,
                "floor_tokens": 256,
                "timeout_ms": 30_000,
            }),
        )
        .await;
        assert!(
            response["error"].is_null(),
            "compact_member must succeed: {response:#?}"
        );
        let result = &response["result"];
        assert_eq!(
            result["compaction_applied"],
            Value::Bool(true),
            "{result:#?}"
        );
        let reported_before = result["messages_before"].as_u64().expect("messages_before");
        let reported_after = result["messages_after"].as_u64().expect("messages_after");
        assert!(
            reported_after < reported_before,
            "compaction must shrink the transcript: {result:#?}"
        );
        assert!(
            result["last_rewrite_reason"]
                .as_str()
                .is_some_and(|reason| reason.to_lowercase().contains("compact")),
            "the landed rewrite must be compaction-semantic: {result:#?}"
        );
        assert!(
            harness.floors.get(&harness.identity).is_none(),
            "the floor registry must be disarmed after the verb"
        );

        // Restore evidence: the post-verb build must be back on the original
        // profile threshold. The recent turns alone (~5k reported input
        // tokens) are far past the 256-token floor, so a still-armed floor
        // would compact again on this very turn.
        // Both reads are on the DURABLE session surface, and `run_turn` returns
        // on the identity's COMPLETION CURSOR, which leads it (same clock split
        // documented on `transcript_len` and already fixed once in the sibling
        // timeout test). Sampling the surface once, at cursor timing, made this
        // read the append before it landed and report `3 -> 3` - a lagging
        // write and a wrongly re-compacting build are indistinguishable in a
        // single sample. Baseline is settled so it cannot drift upward on its
        // own and satisfy the comparison without an append; the growth itself
        // is then polled under the structural backstop, so a build that really
        // does re-compact never satisfies it and fails naming what never
        // happened. The baseline is taken after the turn before it, named:
        // the verb's maintenance turn, whose rows can still be landing when
        // the verb answers and would otherwise count as the probe's growth.
        harness.wait_for_durable_maintenance_turn().await;
        let count_after_verb = harness.settled_transcript_count().await;
        harness.run_turn("post-verb probe turn".to_string()).await;
        crate::test_wait::poll_until(
            &format!(
                "the restored build appended to the durable transcript instead of re-compacting \
                 (still {count_after_verb} messages)"
            ),
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || harness.transcript_facts().await.0 > count_after_verb,
        )
        .await;

        // Authorization shape: an identity the gateway does not own is a
        // typed refusal, not a fall-through.
        let response = rpc(
            &harness,
            "meta/compact_member",
            serde_json::json!({ "identity": "nobody:here" }),
        )
        .await;
        assert_eq!(
            response["error"]["code"],
            serde_json::json!(-32001),
            "an unowned identity must surface the typed unknown-identity refusal: {response:#?}"
        );

        harness.teardown().await;
    }

    /// The words of an answer given while the call's temporary threshold
    /// may be on the member, as the reference documents them.
    const THRESHOLD_MAY_REMAIN: &str = "the temporary threshold may still be on the member";

    /// A host customizer that refuses every build.
    struct RefusesBuilds;

    #[async_trait]
    impl crate::identity_first::contracts::AgentCustomizer for RefusesBuilds {
        async fn customize_build(
            &self,
            _context: &crate::identity_first::AgentBuildContext,
            _spec: &DurableAgentSpec,
            _draft: &mut crate::identity_first::AgentBuildDraft,
        ) -> Result<(), crate::identity_first::CustomizerError> {
            Err(crate::identity_first::CustomizerError::BuildFailed(
                "the host refuses the build".to_string(),
            ))
        }
    }

    /// `meta/compact_member` on a configured identity whose host refuses the
    /// build the verb's rebuild asks for, over the production bridge: the
    /// verb fails at its first rebuild, and nothing of the identity has
    /// changed. Core still holds its member on the session it had, and that
    /// session does not read archived, by the reading a start's restore
    /// takes of a session that owns mobs.
    ///
    /// RED when the rebuild retires a configured identity's member before
    /// its wake: the wake's seat is then refused, Core holds no member, and
    /// the session reads archived.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_whose_rebuild_the_host_refuses_keeps_the_member_on_its_session() {
        let harness = operator_verb_harness("worker:main", "operator-compact-refused").await;
        harness.run_turn("a first turn".to_string()).await;
        let member =
            crate::member_comms_id::roster_member_id_for_identity(harness.identity.as_str());
        let seated = async || {
            harness
                .runtime
                .mob_handle()
                .get_member(&member)
                .await
                .expect("Core's roster reads")
                .and_then(|entry| entry.bridge_session_id().cloned())
        };
        let session = seated().await.expect("Core holds the member on a session");
        let observed = async || {
            harness
                .concrete
                .observe_live_durable_source(&session)
                .await
                .expect("the session's durable source is observed")
        };
        assert!(
            matches!(
                observed().await,
                meerkat_session::LiveDurableSourceObservation::Committed { .. }
            ),
            "before the verb the session reads committed"
        );
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(RefusesBuilds)
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;

        let response = rpc(
            &harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias,
                "floor_tokens": 256,
                "timeout_ms": 30_000,
            }),
        )
        .await;

        assert!(
            response
                .to_string()
                .contains("compact_member_rebuild_failed"),
            "the verb fails at its rebuild: {response:#?}"
        );
        let after = (seated().await, observed().await);
        assert!(
            matches!(
                &after,
                (
                    Some(held),
                    meerkat_session::LiveDurableSourceObservation::Committed { .. }
                ) if *held == session
            ),
            "Core still holds the member on the session it had, and the session does not read \
             archived: (the member's session, the session's durable source) = {after:?}"
        );
        harness.teardown().await;
    }

    /// Take every place the mob's session service has for sessions with live
    /// work, and answer them: while they are held, the build of a session is
    /// refused for the session limit, as it is when other sessions' work
    /// holds them. The identity's own member holds none between its turns,
    /// so its runtime is settled first. Dropping the answer gives the places
    /// back.
    async fn take_every_session_place(
        harness: &OperatorVerbHarness,
    ) -> Vec<meerkat_session::RuntimeContextAdmissionGuard> {
        harness
            .wait_for_runtime_settled("the member's turns before the session limit is filled")
            .await;
        let mut places = Vec::new();
        while let Ok(place) = harness.concrete.reserve_create_session_admission().await {
            assert!(
                places.len() < 1024,
                "the mob's session service has a limit on sessions with live work"
            );
            places.push(place);
        }
        places
    }

    /// The runtime id of the member Core holds for the harness's identity:
    /// another one once Core has seated the member's successor.
    async fn seated_runtime_id(harness: &OperatorVerbHarness) -> meerkat_mob::ids::AgentRuntimeId {
        let member =
            crate::member_comms_id::roster_member_id_for_identity(harness.identity.as_str());
        harness
            .runtime
            .mob_handle()
            .get_member(&member)
            .await
            .expect("Core's roster reads")
            .expect("Core holds the member")
            .agent_runtime_id
    }

    /// A long conversation: enough turns for a compaction to have an older
    /// region to fold, on the profile's own threshold, so none has run.
    async fn seed_a_long_conversation(harness: &OperatorVerbHarness) {
        let fat = "seeded transcript ballast ".repeat(160);
        for turn in 0..8 {
            harness.run_turn(format!("turn {turn}: {fat}")).await;
        }
        assert_eq!(
            (
                harness.seat_threshold().await,
                harness.summary_requests.load(Ordering::SeqCst),
            ),
            (None, 0),
            "before the call the member follows its role's threshold and has not compacted"
        );
    }

    /// `meta/compact_member` with the floor an operator names to force a
    /// compaction of a long conversation.
    async fn compact_with_a_low_floor(harness: &OperatorVerbHarness) -> Value {
        rpc(
            harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias,
                "floor_tokens": 256,
                "timeout_ms": 30_000,
            }),
        )
        .await
    }

    /// `meta/compact_member` whose first rebuild seats Core's successor with
    /// the temporary threshold and then cannot wake it: the mob's session
    /// service has no place for the wake's build, because every place is
    /// taken, so Core refuses the wake and the member stays seated. The call
    /// answers the wake's failure at stage `floor_install`, and the
    /// threshold it installed does not outlive it: the call's registry entry
    /// is gone and the member's seat (what a later build and a restart read)
    /// carries no threshold. Once there is a place for it, the member's next
    /// ordinary turn runs on the session it had and does not compact.
    ///
    /// RED when the failed rebuild returns with the threshold on the seat:
    /// the seat reads 256 after a call that answered it had failed, and the
    /// member builds with it at its next wake.
    async fn assert_a_first_rebuild_whose_wake_fails_leaves_no_threshold(
        harness: &OperatorVerbHarness,
    ) {
        seed_a_long_conversation(harness).await;
        let session_before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id;
        let seated_before = seated_runtime_id(harness).await;
        let places = take_every_session_place(harness).await;

        let response = compact_with_a_low_floor(harness).await;

        let data = &response["error"]["data"];
        assert_eq!(
            (
                data["kind"].as_str(),
                data["stage"].as_str(),
                seated_runtime_id(harness).await != seated_before,
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (
                Some("compact_member_rebuild_failed"),
                Some("floor_install"),
                true,
                None,
                None,
            ),
            "(kind, stage, whether Core seated the member's successor before its wake failed, the \
             registry's floor, the seat's threshold after the call), with {} places taken: \
             {response:#}",
            places.len()
        );

        drop(places);
        harness
            .run_turn("a turn after the failed call".to_string())
            .await;
        assert_eq!(
            (
                harness
                    .identity_runtime
                    .status(&harness.identity)
                    .await
                    .expect("the identity's status")
                    .session_id,
                harness.seat_threshold().await,
                harness.summary_requests.load(Ordering::SeqCst),
            ),
            (session_before, None, 0),
            "(the member's session, its seat's threshold, its compactions) after its next turn"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_whose_first_wake_fails_leaves_no_threshold_on_the_seat() {
        let harness = operator_verb_harness("worker:main", "operator-compact-wake-refused").await;
        assert_a_first_rebuild_whose_wake_fails_leaves_no_threshold(&harness).await;
        harness.teardown().await;
    }

    /// The same for an identity whose record is its row in the mob's
    /// identity store: no host step composes such an identity's seat, and
    /// Core is asked to remove the threshold its successor was seated with.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_whose_first_wake_fails_leaves_no_threshold_on_a_rows_seat() {
        let harness =
            operator_verb_harness_of_a_row("keeper", "operator-compact-wake-refused-row").await;
        assert_a_first_rebuild_whose_wake_fails_leaves_no_threshold(&harness).await;
        harness.teardown().await;
    }

    /// A host customizer that composes one build and refuses every later
    /// one.
    struct ComposesOneBuild {
        asked: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl crate::identity_first::contracts::AgentCustomizer for ComposesOneBuild {
        async fn customize_build(
            &self,
            _context: &crate::identity_first::AgentBuildContext,
            _spec: &DurableAgentSpec,
            _draft: &mut crate::identity_first::AgentBuildDraft,
        ) -> Result<(), crate::identity_first::CustomizerError> {
            if self.asked.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(())
            } else {
                Err(crate::identity_first::CustomizerError::BuildFailed(
                    "the host refuses the build".to_string(),
                ))
            }
        }
    }

    /// `meta/compact_member` on a configured identity whose first rebuild
    /// seats Core's successor with the temporary threshold, cannot wake it
    /// (no place, as above), and then cannot take the threshold off the
    /// seat again: the host composed the seat of the first rebuild and
    /// refuses every build after it, so the step that seats the member
    /// without the threshold is refused before Core is asked. The call
    /// answers the wake's failure at stage `floor_install` and says the
    /// threshold may still be on the member; its registry entry stays, and
    /// what it owes is the removal, which the next call for the identity
    /// asks for before anything else:
    ///
    /// - while the host still refuses, a later call answers busy, says the
    ///   threshold may still be on the member and why it could not be taken
    ///   off, and leaves the entry and the seat as they were;
    /// - once the host composes builds again, a later call takes the
    ///   earlier threshold off first. That removal is a step of its own, so
    ///   that a call which fails further on leaves nothing: here its own
    ///   first rebuild's wake still finds no place, its own threshold goes
    ///   again, and the entry is gone although the call failed;
    /// - with a place for the wake, a call compacts.
    ///
    /// RED when the failed rebuild does not try to take the threshold off
    /// (the answer does not say it may still be on the member, and the
    /// registry entry is gone while the seat reads 256), and when a kept
    /// entry answers every later call busy until the process restarts.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_that_cannot_take_its_threshold_off_says_so_and_a_later_call_does() {
        const MAY_STILL_BE_ON: &str = "the temporary threshold may still be on the member";
        let says_it_may_still_be_on = |response: &Value| {
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains(MAY_STILL_BE_ON))
        };
        let harness =
            operator_verb_harness("worker:main", "operator-compact-removal-refused").await;
        seed_a_long_conversation(&harness).await;
        let places = take_every_session_place(&harness).await;
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(ComposesOneBuild {
                asked: std::sync::atomic::AtomicUsize::new(0),
            })
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;

        let response = compact_with_a_low_floor(&harness).await;

        let registry = harness.floors.get(&harness.identity).map(NonZeroU64::get);
        let seat = harness.seat_threshold().await;
        let refused_again = compact_with_a_low_floor(&harness).await;
        let data = &response["error"]["data"];
        assert_eq!(
            (
                data["kind"].as_str(),
                data["stage"].as_str(),
                says_it_may_still_be_on(&response),
                registry,
                seat,
            ),
            (
                Some("compact_member_rebuild_failed"),
                Some("floor_install"),
                true,
                Some(256),
                Some(256),
            ),
            "(kind, stage, whether the answer says the threshold may still be on the member, the \
             registry's floor, the seat's threshold): {response:#}"
        );
        assert_eq!(
            (
                refused_again["error"]["data"]["kind"].as_str(),
                says_it_may_still_be_on(&refused_again),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (Some("compact_member_busy"), true, Some(256), Some(256)),
            "a later call while the host still refuses: (kind, whether the answer says the \
             threshold may still be on the member, the registry's floor, the seat's threshold): \
             {refused_again:#}"
        );

        harness.identity_runtime.set_agent_customizer(None).await;
        let failed_further_on = compact_with_a_low_floor(&harness).await;
        let data = &failed_further_on["error"]["data"];
        assert_eq!(
            (
                data["kind"].as_str(),
                data["stage"].as_str(),
                says_it_may_still_be_on(&failed_further_on),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (
                Some("compact_member_rebuild_failed"),
                Some("floor_install"),
                false,
                None,
                None,
            ),
            "a later call once the host composes builds again, whose own first wake finds no \
             place: (kind, stage, whether the answer says a threshold may still be on the \
             member, the registry's floor, the seat's threshold): {failed_further_on:#}"
        );

        drop(places);
        let compacted = compact_with_a_low_floor(&harness).await;
        assert_eq!(
            (
                compacted["error"].is_null(),
                compacted["result"]["compaction_applied"].as_bool(),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (true, Some(true), None, None),
            "with a place for the wake, a call compacts: (no error, compaction applied, the \
             registry's floor, the seat's threshold): {compacted:#}"
        );
        harness.teardown().await;
    }

    /// A host customizer that composes every build and counts the builds it
    /// is asked for.
    struct CountsBuilds {
        asked: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl crate::identity_first::contracts::AgentCustomizer for CountsBuilds {
        async fn customize_build(
            &self,
            _context: &crate::identity_first::AgentBuildContext,
            _spec: &DurableAgentSpec,
            _draft: &mut crate::identity_first::AgentBuildDraft,
        ) -> Result<(), crate::identity_first::CustomizerError> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// The removal a `meta/compact_member` call left owed (its first
    /// rebuild seated the temporary threshold and could not take it off
    /// again, as in the row above) is tried at the member's deliveries, on
    /// the stock bridge and a real Core:
    ///
    /// - a delivery while the host still refuses the seat's build is
    ///   admitted on the seat with the threshold, and the member runs;
    /// - a delivery that finds the member in that run asks the host for
    ///   nothing and leaves the run and the owed removal as they are;
    /// - the run ends on its own, completed;
    /// - the first delivery after the runtime has recorded the run's end
    ///   takes the threshold off before it is admitted: the registry entry
    ///   is gone, the seat carries no threshold, and the delivery's turn
    ///   runs on that seat and does not compact.
    ///
    /// RED before the delivery door tried the removal: after the delivery
    /// that found the member without work the registry still owed 256 and
    /// the seat still read 256.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_owed_threshold_is_taken_off_at_the_first_delivery_that_finds_the_member_idle() {
        let harness =
            operator_verb_harness("worker:main", "operator-compact-owed-at-delivery").await;
        let registry_and_seat = async |harness: &OperatorVerbHarness| {
            (
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            )
        };
        let deliver = async |harness: &OperatorVerbHarness, text: &str| {
            harness
                .identity_runtime
                .send_admission_tracked(
                    &harness.identity,
                    None,
                    &meerkat_core::ContentInput::Text(text.to_string()),
                    meerkat_core::types::HandlingMode::Queue,
                    None,
                )
                .await
                .expect("the delivery is admitted")
        };
        seed_a_long_conversation(&harness).await;
        let places = take_every_session_place(&harness).await;
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(ComposesOneBuild {
                asked: std::sync::atomic::AtomicUsize::new(0),
            })
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;

        let response = compact_with_a_low_floor(&harness).await;

        assert_eq!(
            (
                response["error"]["data"]["kind"].as_str(),
                registry_and_seat(&harness).await,
            ),
            (
                Some("compact_member_rebuild_failed"),
                (Some(256), Some(256)),
            ),
            "the call leaves its removal owed: (kind, (the registry's floor, the seat's \
             threshold)): {response:#}"
        );
        drop(places);

        // A delivery while the host still refuses the seat's build: the
        // member takes it on the seat with the threshold, and its run is
        // held at its first model call.
        harness.gate_armed.store(true, Ordering::SeqCst);
        let in_flight = harness
            .admit_exact_turn("a turn while the host still refuses the seat")
            .await;
        tokio::time::timeout(Duration::from_secs(30), harness.entered.notified())
            .await
            .expect("the turn's model call parks at the gate");
        assert_eq!(
            registry_and_seat(&harness).await,
            (Some(256), Some(256)),
            "a delivery whose removal the host refuses: (the registry's floor, the seat's \
             threshold)"
        );

        // The host composes builds again. A delivery that finds the member
        // in its run asks for nothing.
        let host = Arc::new(CountsBuilds {
            asked: std::sync::atomic::AtomicUsize::new(0),
        });
        harness
            .identity_runtime
            .set_agent_customizer(Some(
                Arc::clone(&host) as Arc<dyn crate::identity_first::contracts::AgentCustomizer>
            ))
            .await;
        deliver(&harness, "a delivery while the member is in a run").await;
        assert_eq!(
            (
                registry_and_seat(&harness).await,
                host.asked.load(Ordering::SeqCst),
                harness.in_call.load(Ordering::SeqCst),
            ),
            ((Some(256), Some(256)), 0, true),
            "a delivery to a member in a run: ((the registry's floor, the seat's threshold), \
             the builds the host was asked for, whether the run's model call is still held)"
        );

        // The run ends on its own.
        harness.gate_armed.store(false, Ordering::SeqCst);
        harness.release.notify_one();
        let outcome = harness.exact_outcome(&in_flight).await;
        assert!(
            matches!(outcome, meerkat_runtime::CompletionOutcome::Completed(_)),
            "the run the deliveries met completes: {outcome:?}"
        );
        harness
            .wait_for_runtime_settled("after the run the deliveries met")
            .await;

        // The first delivery that finds the member without work.
        let summaries_before = harness.summary_requests.load(Ordering::SeqCst);
        let admission = deliver(&harness, "the first delivery after the run").await;
        assert_eq!(
            (
                registry_and_seat(&harness).await,
                host.asked.load(Ordering::SeqCst) > 0,
            ),
            ((None, None), true),
            "the first delivery that finds the member without work: ((the registry's floor, \
             the seat's threshold), whether the host was asked for the seat's build)"
        );
        harness
            .identity_runtime
            .wait_for_completion(
                &harness.identity,
                admission.completion_baseline,
                Duration::from_secs(30),
            )
            .await
            .expect("the turn on the seat without the threshold completes");
        assert_eq!(
            harness.summary_requests.load(Ordering::SeqCst),
            summaries_before,
            "that turn follows the role's threshold and does not compact"
        );
        harness.teardown().await;
    }

    /// A member whose run has ended and that waits (an operation of its
    /// session that is not terminal, as a wait bound for a job is; here a
    /// background operation that runs) holds work. The removal is left
    /// owed and the member's run ends as in the row above; then:
    ///
    /// - a delivery to the waiting member asks the host for nothing and
    ///   leaves the removal owed; the delivery is admitted, its turn
    ///   completes on the seat with the threshold, and the operation is
    ///   still not terminal afterwards;
    /// - once the wait has ended (the operation completes, and the runtime
    ///   has applied the wake of that end), the next delivery takes the
    ///   threshold off.
    ///
    /// RED before the bridge counted a session's operations that are not
    /// terminal as work: the delivery to the waiting member took the
    /// threshold off.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_owed_threshold_is_not_taken_off_at_a_delivery_while_the_member_waits() {
        use meerkat_core::ops_lifecycle::{
            CompletionCursorConsumer, OperationId, OperationKind, OperationResult, OperationSpec,
            OpsLifecycleRegistry as _,
        };

        let harness =
            operator_verb_harness("worker:main", "operator-compact-owed-while-waiting").await;
        let registry_and_seat = async |harness: &OperatorVerbHarness| {
            (
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            )
        };
        let deliver = async |harness: &OperatorVerbHarness, text: &str| {
            harness
                .identity_runtime
                .send_admission_tracked(
                    &harness.identity,
                    None,
                    &meerkat_core::ContentInput::Text(text.to_string()),
                    meerkat_core::types::HandlingMode::Queue,
                    None,
                )
                .await
                .expect("the delivery is admitted")
        };
        seed_a_long_conversation(&harness).await;
        let places = take_every_session_place(&harness).await;
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(ComposesOneBuild {
                asked: std::sync::atomic::AtomicUsize::new(0),
            })
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;

        let response = compact_with_a_low_floor(&harness).await;

        assert_eq!(
            (
                response["error"]["data"]["kind"].as_str(),
                registry_and_seat(&harness).await,
            ),
            (
                Some("compact_member_rebuild_failed"),
                (Some(256), Some(256)),
            ),
            "the call leaves its removal owed: (kind, (the registry's floor, the seat's \
             threshold)): {response:#}"
        );
        drop(places);

        // A delivery while the host still refuses the seat's build: the
        // member takes it on the seat with the threshold, and its run is
        // held at its first model call.
        harness.gate_armed.store(true, Ordering::SeqCst);
        let in_flight = harness
            .admit_exact_turn("a turn while the host still refuses the seat")
            .await;
        tokio::time::timeout(Duration::from_secs(30), harness.entered.notified())
            .await
            .expect("the turn's model call parks at the gate");
        assert_eq!(
            registry_and_seat(&harness).await,
            (Some(256), Some(256)),
            "a delivery whose removal the host refuses: (the registry's floor, the seat's \
             threshold)"
        );

        // The host composes builds again. A delivery that finds the member
        // in its run asks for nothing.
        let host = Arc::new(CountsBuilds {
            asked: std::sync::atomic::AtomicUsize::new(0),
        });
        harness
            .identity_runtime
            .set_agent_customizer(Some(
                Arc::clone(&host) as Arc<dyn crate::identity_first::contracts::AgentCustomizer>
            ))
            .await;
        deliver(&harness, "a delivery while the member is in a run").await;
        assert_eq!(
            (
                registry_and_seat(&harness).await,
                host.asked.load(Ordering::SeqCst),
                harness.in_call.load(Ordering::SeqCst),
            ),
            ((Some(256), Some(256)), 0, true),
            "a delivery to a member in a run: ((the registry's floor, the seat's threshold), \
             the builds the host was asked for, whether the run's model call is still held)"
        );

        // The run ends on its own.
        harness.gate_armed.store(false, Ordering::SeqCst);
        harness.release.notify_one();
        let outcome = harness.exact_outcome(&in_flight).await;
        assert!(
            matches!(outcome, meerkat_runtime::CompletionOutcome::Completed(_)),
            "the run the deliveries met completes: {outcome:?}"
        );
        harness
            .wait_for_runtime_settled("after the run the deliveries met")
            .await;

        // The member waits: the registry of operations the runtime holds
        // for its session holds one that runs.
        let session = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id
            .expect("the member's session");
        let operations = harness
            .adapter
            .ops_lifecycle_registry(&session)
            .await
            .expect("the runtime holds a registry for the member's session");
        let wait = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: session.clone(),
            display_name: "a-wait-of-the-member".to_string(),
            source_label: "operator-methods-rows".to_string(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        };
        let wait_id = wait.id.clone();
        operations
            .register_operation(wait)
            .expect("register the member's operation");
        operations
            .provisioning_succeeded(&wait_id)
            .expect("the member's operation runs");
        let waits = || {
            operations
                .list_operations()
                .expect("the session's operations list")
                .iter()
                .any(|operation| operation.id == wait_id && !operation.terminal)
        };
        assert!(
            waits(),
            "the session's registry lists the member's operation as not terminal"
        );

        // A delivery while the member waits asks the host for nothing and
        // leaves the owed removal as it is. Its turn runs on the seat with
        // the threshold, and the operation runs on.
        let while_waiting = deliver(&harness, "a delivery while the member waits").await;
        let turn = harness
            .identity_runtime
            .wait_for_completion(
                &harness.identity,
                while_waiting.completion_baseline,
                Duration::from_secs(30),
            )
            .await;
        harness
            .wait_for_runtime_settled("after the delivery to the waiting member")
            .await;
        assert_eq!(
            (
                host.asked.load(Ordering::SeqCst),
                registry_and_seat(&harness).await,
                turn.is_ok(),
                waits(),
            ),
            (0, (Some(256), Some(256)), true, true),
            "a delivery to a member that waits: (the builds the host was asked for, (the \
             registry's floor, the seat's threshold), whether the delivery's turn completed, \
             whether the member's operation is still not terminal): {turn:?}"
        );

        // The wait ends: the operation completes. The end of such an
        // operation wakes its idle owner: the runtime injects that wake, and
        // the row waits until it is applied and its run's end is recorded.
        let injected_cursor = || {
            operations
                .completion_cursor(CompletionCursorConsumer::RuntimeInjected)
                .expect("the runtime's injected cursor")
                .unwrap_or(0)
        };
        let injected_before = injected_cursor();
        operations
            .complete_operation(
                &wait_id,
                OperationResult {
                    id: wait_id.clone(),
                    content: "done".to_string(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect("the member's operation completes");
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if injected_cursor() > injected_before
                    && !harness.adapter.session_has_active_inputs(&session).await
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the wake of the operation's end is injected and applied");
        harness
            .wait_for_runtime_settled("after the member's wait has ended")
            .await;

        // The first delivery after the wait has ended finds the member
        // without work and takes the threshold off.
        let admission = deliver(&harness, "the first delivery after the wait").await;
        assert_eq!(
            (
                registry_and_seat(&harness).await,
                host.asked.load(Ordering::SeqCst) > 0,
            ),
            ((None, None), true),
            "the first delivery after the member's wait has ended: ((the registry's floor, \
             the seat's threshold), whether the host was asked for the seat's build)"
        );
        harness
            .identity_runtime
            .wait_for_completion(
                &harness.identity,
                admission.completion_baseline,
                Duration::from_secs(30),
            )
            .await
            .expect("the turn on the seat without the threshold completes");
        harness.teardown().await;
    }

    /// A member under whose session another member is seated (a delegate or
    /// a helper of the member: an operation of its session of kind
    /// `MobMemberChild` that is not terminal) holds work. The member's own
    /// seat is an operation of the same kind and status in the same
    /// registry; the session each one's source names tells them apart. The
    /// removal is left owed and the member's run ends as in the rows above;
    /// then:
    ///
    /// - the registry of the member's session lists two operations of kind
    ///   `MobMemberChild` in `Running`: the member's own seat, whose source
    ///   names the member's session, and the delegate's, whose source names
    ///   the delegate's session;
    /// - a delivery while the delegate works asks the host for nothing and
    ///   leaves the removal owed; the delivery is admitted, its turn
    ///   completes on the seat with the threshold, and the delegate's
    ///   operation is still not terminal afterwards;
    /// - once the delegate has ended (its operation is retired), the next
    ///   delivery takes the threshold off.
    ///
    /// RED before the bridge told the session's own seat from a member
    /// seated under it: the delivery took the threshold off while the
    /// delegate worked.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_owed_threshold_is_not_taken_off_at_a_delivery_while_a_delegate_of_the_member_works()
    {
        use meerkat_core::ops_lifecycle::{
            OperationId, OperationKind, OperationSource, OperationSpec, OperationStatus,
            OpsLifecycleRegistry as _,
        };

        let harness =
            operator_verb_harness("worker:main", "operator-compact-owed-while-delegating").await;
        let registry_and_seat = async |harness: &OperatorVerbHarness| {
            (
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            )
        };
        let deliver = async |harness: &OperatorVerbHarness, text: &str| {
            harness
                .identity_runtime
                .send_admission_tracked(
                    &harness.identity,
                    None,
                    &meerkat_core::ContentInput::Text(text.to_string()),
                    meerkat_core::types::HandlingMode::Queue,
                    None,
                )
                .await
                .expect("the delivery is admitted")
        };
        seed_a_long_conversation(&harness).await;
        let places = take_every_session_place(&harness).await;
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(ComposesOneBuild {
                asked: std::sync::atomic::AtomicUsize::new(0),
            })
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;

        let response = compact_with_a_low_floor(&harness).await;

        assert_eq!(
            (
                response["error"]["data"]["kind"].as_str(),
                registry_and_seat(&harness).await,
            ),
            (
                Some("compact_member_rebuild_failed"),
                (Some(256), Some(256)),
            ),
            "the call leaves its removal owed: (kind, (the registry's floor, the seat's \
             threshold)): {response:#}"
        );
        drop(places);

        // A delivery while the host still refuses the seat's build: the
        // member takes it on the seat with the threshold, and its run is
        // held at its first model call.
        harness.gate_armed.store(true, Ordering::SeqCst);
        let in_flight = harness
            .admit_exact_turn("a turn while the host still refuses the seat")
            .await;
        tokio::time::timeout(Duration::from_secs(30), harness.entered.notified())
            .await
            .expect("the turn's model call parks at the gate");
        assert_eq!(
            registry_and_seat(&harness).await,
            (Some(256), Some(256)),
            "a delivery whose removal the host refuses: (the registry's floor, the seat's \
             threshold)"
        );

        // The host composes builds again. A delivery that finds the member
        // in its run asks for nothing.
        let host = Arc::new(CountsBuilds {
            asked: std::sync::atomic::AtomicUsize::new(0),
        });
        harness
            .identity_runtime
            .set_agent_customizer(Some(
                Arc::clone(&host) as Arc<dyn crate::identity_first::contracts::AgentCustomizer>
            ))
            .await;
        deliver(&harness, "a delivery while the member is in a run").await;
        assert_eq!(
            (
                registry_and_seat(&harness).await,
                host.asked.load(Ordering::SeqCst),
                harness.in_call.load(Ordering::SeqCst),
            ),
            ((Some(256), Some(256)), 0, true),
            "a delivery to a member in a run: ((the registry's floor, the seat's threshold), \
             the builds the host was asked for, whether the run's model call is still held)"
        );

        // The run ends on its own.
        harness.gate_armed.store(false, Ordering::SeqCst);
        harness.release.notify_one();
        let outcome = harness.exact_outcome(&in_flight).await;
        assert!(
            matches!(outcome, meerkat_runtime::CompletionOutcome::Completed(_)),
            "the run the deliveries met completes: {outcome:?}"
        );
        harness
            .wait_for_runtime_settled("after the run the deliveries met")
            .await;

        // A delegate of the member works. The registry of operations the
        // runtime holds for the member's session gets the operation of a
        // member seated under that session, with the fields the mob
        // registers such a member with: of kind `MobMemberChild`, owned by
        // the session that seats it, and its source (and child session)
        // the seated member's own session, which is not the member's.
        let session = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id
            .expect("the member's session");
        let operations = harness
            .adapter
            .ops_lifecycle_registry(&session)
            .await
            .expect("the runtime holds a registry for the member's session");
        let delegate_session = meerkat_core::SessionId::new();
        let delegate = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: session.clone(),
            display_name: "a-delegate-of-the-member".to_string(),
            source_label: "mob_member".to_string(),
            operation_source: Some(OperationSource::session_child(delegate_session.clone())),
            child_session_id: Some(delegate_session.clone()),
            expect_peer_channel: true,
        };
        let delegate_id = delegate.id.clone();
        operations
            .register_operation(delegate)
            .expect("register the delegate's operation");
        operations
            .provisioning_succeeded(&delegate_id)
            .expect("the delegate is seated");
        let delegate_works = || {
            operations
                .list_operations()
                .expect("the session's operations list")
                .iter()
                .any(|operation| operation.id == delegate_id && !operation.terminal)
        };

        // The registry now lists two operations of kind `MobMemberChild` in
        // `Running`: the member's own seat and the delegate's. The session
        // each one's source names tells them apart.
        let seated = operations
            .list_operations()
            .expect("the session's operations list")
            .into_iter()
            .filter(|operation| {
                operation.kind == OperationKind::MobMemberChild
                    && operation.status == OperationStatus::Running
            })
            .collect::<Vec<_>>();
        let named_by = |named: &meerkat_core::SessionId| {
            let source = OperationSource::session_child(named.clone());
            seated
                .iter()
                .filter(|operation| operation.operation_source.as_ref() == Some(&source))
                .map(|operation| operation.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (
                seated.len(),
                named_by(&session).len(),
                named_by(&delegate_session) == [delegate_id.clone()],
            ),
            (2, 1, true),
            "the registry of the member's session lists two operations of kind MobMemberChild \
             in Running, told apart by the session their source names: (how many it lists, how \
             many of them name the member's own session, whether the one that names the \
             delegate's session is the delegate's operation): {seated:#?}"
        );

        // A delivery while the delegate works asks the host for nothing and
        // leaves the owed removal as it is. Its turn runs on the seat with
        // the threshold, and the delegate's operation runs on.
        let while_delegating = deliver(&harness, "a delivery while a delegate works").await;
        let turn = harness
            .identity_runtime
            .wait_for_completion(
                &harness.identity,
                while_delegating.completion_baseline,
                Duration::from_secs(30),
            )
            .await;
        harness
            .wait_for_runtime_settled("after the delivery while the delegate works")
            .await;
        assert_eq!(
            (
                host.asked.load(Ordering::SeqCst),
                registry_and_seat(&harness).await,
                turn.is_ok(),
                delegate_works(),
            ),
            (0, (Some(256), Some(256)), true, true),
            "a delivery to a member whose delegate works: (the builds the host was asked for, \
             (the registry's floor, the seat's threshold), whether the delivery's turn \
             completed, whether the delegate's operation is still not terminal): {turn:?}"
        );

        // The delegate ends: its operation is retired, as the mob retires
        // the operation of a member that ends. The end of a member's
        // operation wakes nobody: the runtime injects no input for it, as
        // it does for the end of a wait in the row above. So there is no
        // wake to wait for, and the row waits until the runtime holds no
        // input and no run for the member's session.
        operations
            .request_retire(&delegate_id)
            .expect("the delegate's retirement starts");
        operations
            .mark_retired(&delegate_id)
            .expect("the delegate's retirement ends");
        assert!(
            !delegate_works(),
            "the session's registry lists the delegate's operation as terminal"
        );
        harness
            .wait_for_runtime_settled("after the delegate has ended")
            .await;

        // The first delivery after the delegate has ended finds the member
        // without work and takes the threshold off.
        let admission = deliver(&harness, "the first delivery after the delegate").await;
        assert_eq!(
            (
                registry_and_seat(&harness).await,
                host.asked.load(Ordering::SeqCst) > 0,
            ),
            ((None, None), true),
            "the first delivery after the delegate has ended: ((the registry's floor, the \
             seat's threshold), whether the host was asked for the seat's build)"
        );
        harness
            .identity_runtime
            .wait_for_completion(
                &harness.identity,
                admission.completion_baseline,
                Duration::from_secs(30),
            )
            .await
            .expect("the turn on the seat without the threshold completes");
        harness.teardown().await;
    }

    /// What a method of a record store answers.
    type StoreResult<T> = Result<T, crate::runtime::MetadataStoreError>;

    /// A record store without the three compaction floor methods, as a
    /// store written before they existed: it leaves them at the trait's
    /// provided forms, which keep nothing and say so. Every other method is
    /// an in-memory store's.
    #[derive(Default)]
    struct WithoutFloorMethods {
        inner: crate::runtime::InMemoryMetadataStore,
    }

    #[async_trait::async_trait]
    impl crate::runtime::PersistentMetadataStore for WithoutFloorMethods {
        async fn get_subscription_cursor(&self, mob_id: &str) -> StoreResult<Option<u64>> {
            self.inner.get_subscription_cursor(mob_id).await
        }

        async fn set_subscription_cursor(&self, mob_id: &str, cursor: u64) -> StoreResult<()> {
            self.inner.set_subscription_cursor(mob_id, cursor).await
        }

        async fn identity_tool_record(
            &self,
            mob_id: &str,
            identity: &str,
        ) -> StoreResult<Option<crate::runtime::IdentityToolRecord>> {
            self.inner.identity_tool_record(mob_id, identity).await
        }

        async fn set_identity_tool_record(
            &self,
            record: &crate::runtime::IdentityToolRecord,
        ) -> StoreResult<()> {
            self.inner.set_identity_tool_record(record).await
        }

        async fn load_identity_rotation_intents(
            &self,
            mob_id: &str,
        ) -> StoreResult<Vec<crate::runtime::IdentityRotationIntent>> {
            self.inner.load_identity_rotation_intents(mob_id).await
        }

        async fn set_identity_rotation_intent(
            &self,
            intent: &crate::runtime::IdentityRotationIntent,
        ) -> StoreResult<()> {
            self.inner.set_identity_rotation_intent(intent).await
        }

        async fn clear_identity_rotation_intent(
            &self,
            mob_id: &str,
            identity: &str,
        ) -> StoreResult<()> {
            self.inner
                .clear_identity_rotation_intent(mob_id, identity)
                .await
        }

        async fn lifecycle_projection_cursor(
            &self,
            mob_id: &str,
        ) -> StoreResult<Option<crate::runtime::LifecycleProjectionCursor>> {
            self.inner.lifecycle_projection_cursor(mob_id).await
        }

        async fn set_lifecycle_projection_cursor(
            &self,
            cursor: &crate::runtime::LifecycleProjectionCursor,
        ) -> StoreResult<()> {
            self.inner.set_lifecycle_projection_cursor(cursor).await
        }

        async fn lifecycle_effect_intent(
            &self,
            mob_id: &str,
            key: &crate::runtime::LifecycleIntentKey,
        ) -> StoreResult<Option<crate::runtime::LifecycleEffectIntent>> {
            self.inner.lifecycle_effect_intent(mob_id, key).await
        }

        async fn set_lifecycle_effect_intent(
            &self,
            intent: &crate::runtime::LifecycleEffectIntent,
        ) -> StoreResult<()> {
            self.inner.set_lifecycle_effect_intent(intent).await
        }

        async fn clear_lifecycle_effect_intent(
            &self,
            mob_id: &str,
            key: &crate::runtime::LifecycleIntentKey,
        ) -> StoreResult<()> {
            self.inner.clear_lifecycle_effect_intent(mob_id, key).await
        }

        async fn lifecycle_effect_intents(
            &self,
            mob_id: &str,
        ) -> StoreResult<Vec<crate::runtime::LifecycleEffectIntent>> {
            self.inner.lifecycle_effect_intents(mob_id).await
        }

        async fn record_lifecycle_effect_failure(
            &self,
            failure: &crate::runtime::LifecycleEffectFailure,
        ) -> StoreResult<()> {
            self.inner.record_lifecycle_effect_failure(failure).await
        }

        async fn lifecycle_effect_failures(
            &self,
            mob_id: &str,
            skip: usize,
            limit: usize,
        ) -> StoreResult<Vec<crate::runtime::LifecycleEffectFailure>> {
            self.inner
                .lifecycle_effect_failures(mob_id, skip, limit)
                .await
        }

        async fn prune_lifecycle_effect_failures(
            &self,
            mob_id: &str,
            keep: usize,
        ) -> StoreResult<usize> {
            self.inner
                .prune_lifecycle_effect_failures(mob_id, keep)
                .await
        }

        async fn release_mob_records(
            &self,
            mob_id: &str,
        ) -> StoreResult<crate::runtime::MobRecordsRelease> {
            self.inner.release_mob_records(mob_id).await
        }
    }

    /// The answer of a `meta/compact_member` call that ends with its
    /// removal owed: the host composes the build of the seat with the
    /// threshold and refuses every build after it, and every session place
    /// is taken, so the wake fails and the threshold cannot be taken off
    /// again. The mob is `mob`, and the identity runtime keeps its identity
    /// records in `records`, or in its own store for the life of the
    /// process where `None`.
    async fn answer_that_leaves_its_removal_owed(
        mob: &str,
        records: Option<Arc<dyn crate::runtime::PersistentMetadataStore>>,
    ) -> Value {
        let harness = operator_verb_harness("worker:main", mob).await;
        if let Some(records) = records {
            harness
                .identity_runtime
                .set_identity_records(records, mob.to_string());
        }
        seed_a_long_conversation(&harness).await;
        let places = take_every_session_place(&harness).await;
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(ComposesOneBuild {
                asked: std::sync::atomic::AtomicUsize::new(0),
            })
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;

        let response = compact_with_a_low_floor(&harness).await;

        drop(places);
        harness.teardown().await;
        response
    }

    /// (kind, whether the message ends with the clause on a restart and
    /// then with the words every such answer ends with) of an answer.
    fn kind_and_restart_clause(response: &Value) -> (Option<&str>, Option<bool>) {
        (
            response["error"]["data"]["kind"].as_str(),
            response["error"]["message"].as_str().map(|message| {
                message.ends_with(
                    "a gateway restart forgets that its removal is owed; the temporary threshold \
                     may still be on the member",
                )
            }),
        )
    }

    /// The answer of a call that ends with its removal owed says when a
    /// gateway restart forgets that removal. The harness's identity runtime
    /// keeps its identity records for the life of the process, so the
    /// answer ends with that clause and then with the words every such
    /// answer ends with. The row for a stopped process below shows the
    /// answer without the clause, over a store that keeps the record across
    /// restarts.
    ///
    /// RED before the answer named the forgetting: it ended with the fixed
    /// words alone.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_owed_thresholds_answer_says_when_a_restart_forgets_it() {
        let response =
            answer_that_leaves_its_removal_owed("operator-compact-owed-forgotten", None).await;

        assert_eq!(
            kind_and_restart_clause(&response),
            (Some("compact_member_rebuild_failed"), Some(true)),
            "a call that leaves its removal owed, over records kept for the life of the \
             process: (kind, whether the answer ends with the clause on a restart and the \
             fixed words): {response:#}"
        );
    }

    /// The same over a record store without the three compaction floor
    /// methods, as a store written before they existed: their provided
    /// forms keep nothing and say so, the step goes on, and the answer of a
    /// call that ends with its removal owed carries the clause. The store
    /// lists no record.
    ///
    /// RED before the answer named the forgetting: it ended with the fixed
    /// words alone.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_owed_thresholds_answer_over_a_store_without_the_floor_methods_says_so_too() {
        const MOB: &str = "operator-compact-owed-no-floor-methods";
        let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
            Arc::new(WithoutFloorMethods::default());

        let response = answer_that_leaves_its_removal_owed(MOB, Some(Arc::clone(&records))).await;

        assert_eq!(
            (
                kind_and_restart_clause(&response),
                records
                    .compaction_floor_records(MOB)
                    .await
                    .expect("the compaction floor records list")
                    .len(),
            ),
            ((Some("compact_member_rebuild_failed"), Some(true)), 0),
            "a call that leaves its removal owed, over a store without the compaction floor \
             methods: ((kind, whether the answer ends with the clause on a restart and the \
             fixed words), how many records the store lists): {response:#}"
        );
    }

    /// The removal a `meta/compact_member` call left owed (as in the rows
    /// above) outlives the process that owed it, on the stock bridge and a
    /// real Core. The harness's identity runtime keeps its identity records
    /// in a SQLite store on a file the row holds, as a gateway's composition
    /// hands it one, and the next process opens that file again:
    ///
    /// - the call seats the temporary threshold and cannot take it off
    ///   again, and its answer does not say that a gateway restart forgets
    ///   the removal: the store keeps the record across restarts; a turn of
    ///   the member then runs on that seat, while the host still refuses
    ///   the seat's build, and ends;
    /// - the store lists one record, for the identity and the threshold,
    ///   with the head of Core's journal the step read;
    /// - the next process is a second identity runtime, composed as the
    ///   harness composes its own over the same mob and session service,
    ///   with the floor registry of a bridge of its own, which holds
    ///   nothing, the same record store, and a host that composes every
    ///   build. Its first delivery takes the threshold off before it is
    ///   admitted: the seat carries no threshold, the host was asked for the
    ///   seat's build, and the store lists no record.
    ///
    /// RED before the runtime recorded the floor: the store listed no
    /// record.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_owed_threshold_a_stopped_process_left_is_taken_off_at_the_next_process_first_delivery()
     {
        const MOB: &str = "operator-compact-owed-across-a-restart";
        const DELIVERY: &str = "the first delivery of the next process";
        let harness = operator_verb_harness("worker:main", MOB).await;
        let records_dir = tempfile::tempdir().expect("a directory for the identity records");
        let records_path = records_dir.path().join("meta.sqlite");
        let records: Arc<dyn crate::runtime::PersistentMetadataStore> = Arc::new(
            crate::runtime::SqliteMetadataStore::open(&records_path)
                .expect("the identity records' store opens"),
        );
        harness
            .identity_runtime
            .set_identity_records(Arc::clone(&records), MOB.to_string());
        let registry_and_seat = async |harness: &OperatorVerbHarness| {
            (
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            )
        };
        // (identity, floor) of each compaction floor record the store lists.
        let recorded_floors = async |records: &Arc<dyn crate::runtime::PersistentMetadataStore>| {
            records
                .compaction_floor_records(MOB)
                .await
                .expect("the compaction floor records list")
                .into_iter()
                .map(|record| {
                    (
                        record.identity,
                        record.floor.get(),
                        record.asked_after.is_some(),
                    )
                })
                .collect::<Vec<_>>()
        };
        seed_a_long_conversation(&harness).await;
        let places = take_every_session_place(&harness).await;
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(ComposesOneBuild {
                asked: std::sync::atomic::AtomicUsize::new(0),
            })
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;

        let response = compact_with_a_low_floor(&harness).await;

        assert_eq!(
            (
                response["error"]["data"]["kind"].as_str(),
                registry_and_seat(&harness).await,
                response["error"]["message"]
                    .as_str()
                    .map(|message| message.contains("a gateway restart forgets")),
            ),
            (
                Some("compact_member_rebuild_failed"),
                (Some(256), Some(256)),
                Some(false),
            ),
            "the call leaves its removal owed, over a store that keeps the record across \
             restarts: (kind, (the registry's floor, the seat's threshold), whether the answer \
             says that a gateway restart forgets the removal): {response:#}"
        );
        drop(places);

        // A turn while the host still refuses the seat's build: its delivery
        // leaves the removal owed, the member takes it on the seat with the
        // threshold, and the run ends on its own.
        let outcome = harness
            .exact_turn_outcome("a turn while the host still refuses the seat")
            .await;
        assert!(
            matches!(outcome, meerkat_runtime::CompletionOutcome::Completed(_)),
            "the turn on the seat with the threshold completes: {outcome:?}"
        );
        harness
            .wait_for_runtime_settled("after the turn on the seat with the threshold")
            .await;
        assert_eq!(
            (
                registry_and_seat(&harness).await,
                recorded_floors(&records).await,
            ),
            (
                (Some(256), Some(256)),
                vec![(harness.identity.as_str().to_string(), 256, true)],
            ),
            "the process that is about to stop: ((its registry's floor, the seat's threshold), \
             (identity, floor, whether the record keeps a head of Core's journal) of each \
             record the store lists)"
        );

        // The next process: an identity runtime composed as the harness
        // composes its own, over the same mob and session service. Its
        // bridge is its own, so the floor registry it shares holds nothing.
        let continuity_store =
            Arc::new(LocalContinuityStore::in_memory().expect("continuity store"));
        let lease_provider = Arc::new(LocalLeaseProvider::new());
        let bridge = MobSessionBridge::with_session_service(
            harness.runtime.mob_handle(),
            harness.concrete.clone(),
        );
        let floors = bridge.compaction_floors();
        let successor = Arc::new(
            IdentityRuntime::new(IdentityRuntimeConfig {
                continuity_store,
                lease_provider,
                runtime_instance_id: "operator-verb-test-next-process".to_string(),
                has_runtime_store: true,
                durability_policy: DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(bridge)),
                default_timeout: None,
            })
            .with_compaction_floors(floors),
        );
        // The next process opens the record store again, from its file.
        let reopened: Arc<dyn crate::runtime::PersistentMetadataStore> = Arc::new(
            crate::runtime::SqliteMetadataStore::open(&records_path)
                .expect("the next process opens the identity records' store"),
        );
        successor.set_identity_records(Arc::clone(&reopened), MOB.to_string());
        let host = Arc::new(CountsBuilds {
            asked: std::sync::atomic::AtomicUsize::new(0),
        });
        successor
            .set_agent_customizer(Some(
                Arc::clone(&host) as Arc<dyn crate::identity_first::contracts::AgentCustomizer>
            ))
            .await;
        successor
            .register(worker_spec(&harness.identity))
            .await
            .expect("the identity registers");

        // Its first delivery, and the turn the delivery starts.
        successor
            .send_admission_tracked(
                &harness.identity,
                None,
                &meerkat_core::ContentInput::Text(DELIVERY.to_string()),
                meerkat_core::types::HandlingMode::Queue,
                None,
            )
            .await
            .expect("the delivery is admitted");
        harness.wait_for_durable_turn(DELIVERY).await;
        harness
            .wait_for_runtime_settled("after the next process's first delivery")
            .await;

        assert_eq!(
            (
                harness.seat_threshold().await,
                host.asked.load(Ordering::SeqCst) > 0,
                recorded_floors(&reopened).await.len(),
            ),
            (None, true, 0),
            "the next process's first delivery: (the seat's threshold, whether the host was \
             asked for the seat's build, how many records the store lists)"
        );
        harness.teardown().await;
    }

    /// An in-memory record store whose list of the compaction floor records
    /// fails while `lists_fail` is set: a process over it has not read the
    /// records a stopped process left until the list reads.
    #[derive(Default)]
    struct FloorListFaults {
        inner: crate::runtime::InMemoryMetadataStore,
        lists_fail: AtomicBool,
    }

    #[async_trait::async_trait]
    impl crate::runtime::PersistentMetadataStore for FloorListFaults {
        async fn get_subscription_cursor(&self, mob_id: &str) -> StoreResult<Option<u64>> {
            self.inner.get_subscription_cursor(mob_id).await
        }

        async fn set_subscription_cursor(&self, mob_id: &str, cursor: u64) -> StoreResult<()> {
            self.inner.set_subscription_cursor(mob_id, cursor).await
        }

        async fn identity_tool_record(
            &self,
            mob_id: &str,
            identity: &str,
        ) -> StoreResult<Option<crate::runtime::IdentityToolRecord>> {
            self.inner.identity_tool_record(mob_id, identity).await
        }

        async fn set_identity_tool_record(
            &self,
            record: &crate::runtime::IdentityToolRecord,
        ) -> StoreResult<()> {
            self.inner.set_identity_tool_record(record).await
        }

        async fn load_identity_rotation_intents(
            &self,
            mob_id: &str,
        ) -> StoreResult<Vec<crate::runtime::IdentityRotationIntent>> {
            self.inner.load_identity_rotation_intents(mob_id).await
        }

        async fn set_identity_rotation_intent(
            &self,
            intent: &crate::runtime::IdentityRotationIntent,
        ) -> StoreResult<()> {
            self.inner.set_identity_rotation_intent(intent).await
        }

        async fn clear_identity_rotation_intent(
            &self,
            mob_id: &str,
            identity: &str,
        ) -> StoreResult<()> {
            self.inner
                .clear_identity_rotation_intent(mob_id, identity)
                .await
        }

        async fn set_compaction_floor_record(
            &self,
            record: &crate::runtime::CompactionFloorRecord,
        ) -> StoreResult<Option<crate::runtime::RecordRetention>> {
            self.inner.set_compaction_floor_record(record).await
        }

        async fn clear_compaction_floor_record(
            &self,
            mob_id: &str,
            identity: &str,
        ) -> StoreResult<()> {
            self.inner
                .clear_compaction_floor_record(mob_id, identity)
                .await
        }

        async fn compaction_floor_records(
            &self,
            mob_id: &str,
        ) -> StoreResult<Vec<crate::runtime::CompactionFloorRecord>> {
            if self.lists_fail.load(Ordering::SeqCst) {
                return Err(crate::runtime::MetadataStoreError::Io(
                    "floor record lists fail".to_string(),
                ));
            }
            self.inner.compaction_floor_records(mob_id).await
        }

        async fn lifecycle_projection_cursor(
            &self,
            mob_id: &str,
        ) -> StoreResult<Option<crate::runtime::LifecycleProjectionCursor>> {
            self.inner.lifecycle_projection_cursor(mob_id).await
        }

        async fn set_lifecycle_projection_cursor(
            &self,
            cursor: &crate::runtime::LifecycleProjectionCursor,
        ) -> StoreResult<()> {
            self.inner.set_lifecycle_projection_cursor(cursor).await
        }

        async fn lifecycle_effect_intent(
            &self,
            mob_id: &str,
            key: &crate::runtime::LifecycleIntentKey,
        ) -> StoreResult<Option<crate::runtime::LifecycleEffectIntent>> {
            self.inner.lifecycle_effect_intent(mob_id, key).await
        }

        async fn set_lifecycle_effect_intent(
            &self,
            intent: &crate::runtime::LifecycleEffectIntent,
        ) -> StoreResult<()> {
            self.inner.set_lifecycle_effect_intent(intent).await
        }

        async fn clear_lifecycle_effect_intent(
            &self,
            mob_id: &str,
            key: &crate::runtime::LifecycleIntentKey,
        ) -> StoreResult<()> {
            self.inner.clear_lifecycle_effect_intent(mob_id, key).await
        }

        async fn lifecycle_effect_intents(
            &self,
            mob_id: &str,
        ) -> StoreResult<Vec<crate::runtime::LifecycleEffectIntent>> {
            self.inner.lifecycle_effect_intents(mob_id).await
        }

        async fn record_lifecycle_effect_failure(
            &self,
            failure: &crate::runtime::LifecycleEffectFailure,
        ) -> StoreResult<()> {
            self.inner.record_lifecycle_effect_failure(failure).await
        }

        async fn lifecycle_effect_failures(
            &self,
            mob_id: &str,
            skip: usize,
            limit: usize,
        ) -> StoreResult<Vec<crate::runtime::LifecycleEffectFailure>> {
            self.inner
                .lifecycle_effect_failures(mob_id, skip, limit)
                .await
        }

        async fn prune_lifecycle_effect_failures(
            &self,
            mob_id: &str,
            keep: usize,
        ) -> StoreResult<usize> {
            self.inner
                .prune_lifecycle_effect_failures(mob_id, keep)
                .await
        }

        async fn release_mob_records(
            &self,
            mob_id: &str,
        ) -> StoreResult<crate::runtime::MobRecordsRelease> {
            self.inner.release_mob_records(mob_id).await
        }
    }

    /// A `meta/compact_member` call can be the first thing a process does
    /// that reads the compaction floor records a stopped process left: no
    /// delivery read them before it. Here the list of the records fails
    /// while the member's conversation is seeded, so every delivery's read
    /// fails and none has been made; then the store lists a record a
    /// stopped process left for the identity, which keeps no head of Core's
    /// journal and so owes its removal whatever the journal holds, and the
    /// list reads. The seat carries no threshold. The call reads the
    /// records before it reads its registry, takes the owed threshold off
    /// as a step of its own, which costs the member one seat and changes no
    /// threshold, and then compacts as a call does: no error, the
    /// compaction applied, nothing in the registry, no threshold on the
    /// seat, and no record in the store.
    ///
    /// RED without the call's own read of the records: its registry owes
    /// nothing when it starts, its first rebuild makes the read, finds the
    /// removal owed and is refused (`compact_member_rebuild_failed` at
    /// `floor_install`).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_processes_record_is_settled_by_a_call_that_no_delivery_came_before() {
        const MOB: &str = "operator-compact-record-met-by-a-call";
        let harness = operator_verb_harness("worker:main", MOB).await;
        let store = Arc::new(FloorListFaults::default());
        store.lists_fail.store(true, Ordering::SeqCst);
        let records: Arc<dyn crate::runtime::PersistentMetadataStore> = store.clone();
        harness
            .identity_runtime
            .set_identity_records(Arc::clone(&records), MOB.to_string());
        // Every delivery of the seeding reads the records and fails.
        seed_a_long_conversation(&harness).await;

        // What a stopped process left, and a list that reads again.
        let left = crate::runtime::CompactionFloorRecord::new(
            MOB,
            harness.identity.as_str(),
            NonZeroU64::new(256).expect("a floor"),
            "the-stopped-process's-call",
            1_700_000_000_000,
        );
        records
            .set_compaction_floor_record(&left)
            .await
            .expect("the record is written");
        store.lists_fail.store(false, Ordering::SeqCst);
        let host = Arc::new(CountsBuilds {
            asked: std::sync::atomic::AtomicUsize::new(0),
        });
        harness
            .identity_runtime
            .set_agent_customizer(Some(
                Arc::clone(&host) as Arc<dyn crate::identity_first::contracts::AgentCustomizer>
            ))
            .await;
        assert_eq!(
            (
                harness.floors.owed_removal(&harness.identity),
                harness.seat_threshold().await,
                records
                    .compaction_floor_records(MOB)
                    .await
                    .expect("the compaction floor records list")
                    .len(),
            ),
            (None, None, 1),
            "before the call: (the removal the registry owes, the seat's threshold, how many \
             records the store lists)"
        );

        let response = compact_with_a_low_floor(&harness).await;

        let builds = host.asked.load(Ordering::SeqCst);
        assert_eq!(
            (
                response["error"]["data"]["kind"].as_str(),
                response["result"]["compaction_applied"].as_bool(),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
                records
                    .compaction_floor_records(MOB)
                    .await
                    .expect("the compaction floor records list")
                    .len(),
                builds > 0,
            ),
            (None, Some(true), None, None, 0, true),
            "the call that met the stopped process's record: (error kind, compaction applied, \
             the registry's floor, the seat's threshold, how many records the store lists, \
             whether the host was asked for a build; it was asked for {builds}): {response:#}"
        );
        harness.teardown().await;
    }

    /// An admission of the maintenance turn that admits nothing and answers
    /// a refusal that is certain: the turn was not admitted and will not
    /// run.
    struct AdmitsNothing;

    #[async_trait::async_trait]
    impl CompactAdmission for AdmitsNothing {
        async fn dispatch(
            &self,
            _runtime: &crate::identity_first::IdentityRuntime,
            identity: &AgentIdentity,
            _incarnation: &crate::identity_first::runtime::CapturedIncarnation,
            _input: &crate::identity_first::DispatchInput,
        ) -> Result<
            crate::identity_first::runtime::DispatchOutcome,
            crate::identity_first::IdentityRuntimeError,
        > {
            Err(
                crate::identity_first::IdentityRuntimeError::IdentityWakeRetryable {
                    identity: identity.clone(),
                    session_id: None,
                    detail: "the maintenance turn is not admitted".to_string(),
                },
            )
        }
    }

    /// `meta/compact_member` whose first rebuild succeeded, so that the
    /// member is awake with the temporary threshold, and whose maintenance
    /// turn is then not admitted, for certain. No compaction will run, and
    /// the threshold must not outlive the call: the member is rebuilt at
    /// its original threshold before the call answers, as after a turn
    /// that ended for good, and the answer says so by its stage. The
    /// member's next turn runs on the session it had and does not compact.
    ///
    /// RED when the refused admission answers at once: the stage is
    /// `dispatch`, the registry entry is gone, and the seat reads 256.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_whose_maintenance_turn_is_not_admitted_restores_the_profile() {
        let harness =
            operator_verb_harness("worker:main", "operator-compact-admission-refused").await;
        seed_a_long_conversation(&harness).await;
        let session_before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id;
        let observer = meerkat_mob::MobSessionService::acquire_runtime_adapter(
            harness.concrete.as_ref(),
            None,
        )
        .expect("acquire the operator fixture runtime owner")
        .expect("persistent owner");
        let operation = CompactOperation {
            ctx: harness.identity_ctx(),
            identity: harness.identity.clone(),
            expected_alias: None,
            observer,
            admission: Arc::new(AdmitsNothing),
            floors: harness.floors.clone(),
            floor: NonZeroU64::new(256).expect("floor"),
            timeout_ms: 30_000,
            response_id: serde_json::json!(1),
            operation_id: meerkat_core::SessionId::new().to_string(),
        };
        let (sender, _early) = tokio::sync::oneshot::channel();

        let response = harness
            .identity_runtime
            .run_tracked_foreground(async move { Ok(operation.run(sender).await) })
            .await
            .expect("the call answers");

        let error = response.error.expect("the call answers a failure");
        let message = error.message.clone();
        let data = error.data.expect("the failure's data");
        assert_eq!(
            (
                data["kind"].as_str(),
                data["stage"].as_str(),
                message.contains("member rebuilt at its original threshold"),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (
                Some("compact_member_admission_failed"),
                Some("profile_restored"),
                true,
                None,
                None,
            ),
            "(kind, stage, whether the answer says the member was rebuilt at its original \
             threshold, the registry's floor, the seat's threshold): {message}"
        );

        harness
            .run_turn("a turn after the failed call".to_string())
            .await;
        assert_eq!(
            (
                harness
                    .identity_runtime
                    .status(&harness.identity)
                    .await
                    .expect("the identity's status")
                    .session_id,
                harness.seat_threshold().await,
                harness.summary_requests.load(Ordering::SeqCst),
            ),
            (session_before, None, 0),
            "(the member's session, its seat's threshold, its compactions) after its next turn"
        );
        harness.teardown().await;
    }

    /// `meta/compact_member` with a compaction floor serves an identity whose
    /// record is its row in the mob's identity store as it serves a
    /// configured one, over the production bridge and its own floor
    /// registry: the rebuild seats Core's same-session successor with the
    /// floor, the forced compaction lands on the member's own session, the
    /// floor is removed again, and the agent takes its next delivery with
    /// no restart and without compacting again.
    ///
    /// RED before the rebuild named the floor to Core's same-session
    /// successor: the verb answered `identity_store_owned`.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_with_a_floor_serves_an_identity_whose_record_is_its_row() {
        let harness = operator_verb_harness_of_a_row("keeper", "operator-compact-row").await;
        let fat = "seeded transcript ballast ".repeat(160);
        let mut last_seed = String::new();
        for turn in 0..8 {
            last_seed = format!("turn {turn}: {fat}");
            harness.run_turn(last_seed.clone()).await;
        }
        // The count is a lower bound on the durable transcript, which lags
        // the completion cursor `run_turn` returns on: the last seeded turn
        // is waited for by name before it is taken.
        harness.wait_for_durable_turn(&last_seed).await;
        let messages_before = harness.settled_transcript_count().await;
        assert!(
            messages_before >= 16,
            "seed must materialize a fat transcript, got {messages_before}"
        );
        let session_before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id;

        let response = rpc(
            &harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias,
                "floor_tokens": 256,
                "timeout_ms": 30_000,
            }),
        )
        .await;
        assert!(
            response["error"].is_null(),
            "compact_member must succeed: {response:#?}"
        );
        let result = &response["result"];
        assert_eq!(
            result["compaction_applied"],
            Value::Bool(true),
            "{result:#?}"
        );
        assert!(
            result["messages_after"].as_u64() < result["messages_before"].as_u64(),
            "compaction must shrink the transcript: {result:#?}"
        );
        assert!(
            harness.floors.get(&harness.identity).is_none(),
            "the floor registry must be disarmed after the verb"
        );
        assert_eq!(
            harness
                .identity_runtime
                .status(&harness.identity)
                .await
                .expect("the identity's status")
                .session_id,
            session_before,
            "the rebuilds keep the member's session"
        );

        // The next delivery is taken with no restart, by a build without
        // the floor: it appends instead of compacting again. The baseline
        // is taken after the verb's maintenance turn, named: its rows can
        // still be landing when the verb answers and would otherwise count
        // as the probe's growth.
        harness.wait_for_durable_maintenance_turn().await;
        let count_after_verb = harness.settled_transcript_count().await;
        harness.run_turn("post-verb probe turn".to_string()).await;
        crate::test_wait::poll_until(
            &format!(
                "the restored build appended to the durable transcript instead of re-compacting \
                 (still {count_after_verb} messages)"
            ),
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || harness.transcript_facts().await.0 > count_after_verb,
        )
        .await;
        harness.teardown().await;
    }

    /// A young agent's conversation, two short turns, on which the turn a
    /// compaction runs in fails for good right after the compaction's
    /// rewrite: what the call met in the live runs, where the summary of
    /// the one turn a compaction folded was longer than that turn and Core
    /// refused the request the rewrite left no smaller ("compaction is
    /// irreducible at the configured retention"). The scripted client fails
    /// the request after each compaction instead (see
    /// `GatedUsageLlmClient::fail_after_compaction`).
    async fn seed_a_conversation_too_short_to_shrink(harness: &OperatorVerbHarness) {
        harness.fail_after_compaction.store(true, Ordering::SeqCst);
        harness.run_turn("hello".to_string()).await;
        harness.run_turn("one more message".to_string()).await;
        // The callers count the conversation's rows next, on the durable
        // transcript, which lags the completion cursor `run_turn` returns
        // on: the last turn is waited for by name first.
        harness.wait_for_durable_turn("one more message").await;
        assert_eq!(
            (
                harness.seat_threshold().await,
                harness.summary_requests.load(Ordering::SeqCst),
            ),
            (None, 0),
            "before the call the member follows its role's threshold and has not compacted"
        );
    }

    /// `meta/compact_member` with its default floor, as an operator calls it.
    async fn compact_with_the_default_floor(harness: &OperatorVerbHarness) -> Value {
        rpc(
            harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias,
                "timeout_ms": 30_000,
            }),
        )
        .await
    }

    /// The call's answer when its maintenance turn failed right after its
    /// compaction: that turn's own failure, typed.
    fn assert_the_maintenance_turn_failed_after_its_compaction(response: &Value) {
        let data = &response["error"]["data"];
        assert_eq!(
            (
                data["kind"].as_str(),
                data["completion_type"].as_str(),
                response
                    .to_string()
                    .contains(REQUEST_AFTER_COMPACTION_FAILURE),
            ),
            (
                Some("compact_member_completion_failed"),
                Some("abandoned_with_error"),
                true
            ),
            "the call answers its maintenance turn's failure: {response:#}"
        );
    }

    /// `meta/compact_member` on a conversation too short to shrink answers
    /// its maintenance turn's failure, and the temporary threshold does not
    /// outlive the call: the answer says the profile was restored, the
    /// call's registry entry is gone, and the member's seat (what a later
    /// build and a restart read) carries no threshold of its own, right
    /// after the call and after the member is rebuilt once more. The
    /// compaction's rewrite stays in the conversation.
    ///
    /// RED before the call restored the profile on a definite failed
    /// terminal: the answer's stage was `terminal`, the registry kept the
    /// entry, and the seat kept the floor (1024).
    async fn assert_a_failed_short_compaction_restores_the_profile(harness: &OperatorVerbHarness) {
        seed_a_conversation_too_short_to_shrink(harness).await;
        let session_before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id;

        let rows_before = harness.settled_transcript_count().await;
        let response = compact_with_the_default_floor(harness).await;
        assert_the_maintenance_turn_failed_after_its_compaction(&response);
        let registry_after_the_call = harness.floors.get(&harness.identity).map(NonZeroU64::get);
        let seat_after_the_call = harness.seat_threshold().await;
        harness
            .wait_for_runtime_settled("the failed maintenance run before the respawn's retire")
            .await;
        // The failed maintenance turn has no last turn to name: it ended at
        // the request after its compaction and left no assistant row. Its
        // last durable write is the compaction's rewrite, so the count is
        // taken once that rewrite is durable, with the runtime holding no
        // work for the session.
        crate::test_wait::poll_until(
            "the failed maintenance turn's compaction rewrite is durable",
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || {
                harness
                    .transcript_facts()
                    .await
                    .1
                    .is_some_and(|reason| reason.to_lowercase().contains("compact"))
            },
        )
        .await;
        let rows_after = harness.settled_transcript_count().await;
        let (_, last_rewrite) = harness.transcript_facts().await;
        assert!(
            rows_after < rows_before
                && last_rewrite
                    .as_deref()
                    .is_some_and(|reason| reason.to_lowercase().contains("compact")),
            "the compaction's rewrite stays in the conversation: {rows_before} rows before the \
             call, {rows_after} after, last rewrite {last_rewrite:?}"
        );
        harness
            .identity_runtime
            .respawn_tracked(&harness.identity)
            .await
            .expect("the member is rebuilt once more");
        let seat_after_a_rebuild = harness.seat_threshold().await;
        assert_eq!(
            (
                response["error"]["data"]["stage"].as_str(),
                registry_after_the_call,
                seat_after_the_call,
                seat_after_a_rebuild,
            ),
            (Some("profile_restored"), None, None, None),
            "(the answer's stage, the registry's floor, the seat's threshold after the call, the \
             seat's threshold after a rebuild): {response:#}"
        );
        assert_eq!(
            harness
                .identity_runtime
                .status(&harness.identity)
                .await
                .expect("the identity's status")
                .session_id,
            session_before,
            "the rebuilds keep the member's session"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_on_a_conversation_too_short_to_shrink_restores_the_profile() {
        let harness = operator_verb_harness("worker:main", "operator-compact-short").await;
        assert_a_failed_short_compaction_restores_the_profile(&harness).await;
        harness.teardown().await;
    }

    /// The same for an identity whose record is its row in the mob's
    /// identity store: Core's same-session successor carried the floor, and
    /// the restoring rebuild asks Core to remove it.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_on_a_rows_conversation_too_short_to_shrink_restores_the_profile() {
        let harness = operator_verb_harness_of_a_row("keeper", "operator-compact-short-row").await;
        assert_a_failed_short_compaction_restores_the_profile(&harness).await;
        harness.teardown().await;
    }

    /// The ordinary turns after such a call run on the profile's own
    /// threshold: none compacts, and each completes. Four turns cover the
    /// compaction cadence (one attempt per three model requests).
    ///
    /// RED before the call restored the profile: the member kept the floor,
    /// the third model request after the call compacted again, and that
    /// turn ended `abandoned_with_error` as the maintenance turn had.
    #[tokio::test(flavor = "multi_thread")]
    async fn ordinary_turns_after_a_failed_short_compaction_complete() {
        let harness = operator_verb_harness("worker:main", "operator-compact-short-turns").await;
        seed_a_conversation_too_short_to_shrink(&harness).await;
        let response = compact_with_the_default_floor(&harness).await;
        assert_the_maintenance_turn_failed_after_its_compaction(&response);
        let compactions_of_the_call = harness.summary_requests.load(Ordering::SeqCst);

        let mut ends = Vec::new();
        for turn in 0..4 {
            let end = harness
                .exact_turn_outcome(&format!("ordinary turn {turn}"))
                .await;
            ends.push(match end {
                meerkat_runtime::CompletionOutcome::Completed(_) => "completed".to_string(),
                other => format!("{other:?}"),
            });
        }
        assert_eq!(
            (
                ends,
                harness.summary_requests.load(Ordering::SeqCst) - compactions_of_the_call,
            ),
            (vec!["completed".to_string(); 4], 0),
            "(how each ordinary turn after the call ended, the compactions they ran)"
        );
        harness.teardown().await;
    }

    /// A second call right after the failed one is taken: nothing of the
    /// first call still owns the member.
    ///
    /// RED before the call restored the profile: the second call answered
    /// `compact_member_busy` ("a prior compaction floor remains unsettled")
    /// until the gateway restarted.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_compact_call_after_a_failed_short_compaction_is_not_refused_busy() {
        let harness = operator_verb_harness("worker:main", "operator-compact-short-again").await;
        seed_a_conversation_too_short_to_shrink(&harness).await;
        let first = compact_with_the_default_floor(&harness).await;
        assert_the_maintenance_turn_failed_after_its_compaction(&first);

        let second = compact_with_the_default_floor(&harness).await;
        assert_ne!(
            second["error"]["data"]["kind"].as_str(),
            Some("compact_member_busy"),
            "the second call is taken: {second:#}"
        );
        assert_eq!(
            (
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (None, None),
            "the second call leaves no floor either: {second:#}"
        );
        harness.teardown().await;
    }

    /// The guard of the rows above: on a conversation long enough to shrink
    /// the call still succeeds, for an identity whose record is its row too,
    /// and the member's seat carries no threshold of its own afterwards.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_on_a_long_conversation_leaves_no_threshold_on_the_seat() {
        for record_is_its_row in [false, true] {
            let harness = if record_is_its_row {
                operator_verb_harness_of_a_row("keeper", "operator-compact-long-row").await
            } else {
                operator_verb_harness("worker:main", "operator-compact-long").await
            };
            let fat = "seeded transcript ballast ".repeat(160);
            for turn in 0..8 {
                harness.run_turn(format!("turn {turn}: {fat}")).await;
            }
            let response = compact_with_the_default_floor(&harness).await;
            assert!(
                response["error"].is_null(),
                "compact_member must succeed: {response:#}"
            );
            assert_eq!(
                (
                    response["result"]["compaction_applied"].as_bool(),
                    harness.floors.get(&harness.identity).map(NonZeroU64::get),
                    harness.seat_threshold().await,
                ),
                (Some(true), None, None),
                "(compaction applied, the registry's floor, the seat's threshold): {response:#}"
            );
            harness.teardown().await;
        }
    }

    /// The terminal the call reads in place of the maintenance input's own.
    type SubstituteTerminal =
        fn(meerkat_runtime::CompletionOutcome) -> meerkat_runtime::CompletionOutcome;

    /// A substituted terminal's row: its class as `completion_type` names
    /// it, the row's mob id, and the substitution.
    type SubstitutedClass = (&'static str, &'static str, SubstituteTerminal);

    /// Reads the maintenance input's own terminal, then answers
    /// `substitute` of it: a terminal class no scripted run produces.
    struct SubstitutedTerminalObserver {
        inner: Arc<meerkat_runtime::MeerkatMachine>,
        substitute: SubstituteTerminal,
    }

    #[async_trait::async_trait]
    impl CompactCompletionObserver for SubstitutedTerminalObserver {
        async fn observe(
            &self,
            session_id: &meerkat_core::SessionId,
            key: &str,
            input_id: &mut Option<meerkat_core::lifecycle::InputId>,
        ) -> Result<Option<meerkat_runtime::CompletionOutcome>, meerkat_runtime::RuntimeDriverError>
        {
            CompactCompletionObserver::observe(self.inner.as_ref(), session_id, key, input_id)
                .await
                .map(|terminal| terminal.map(self.substitute))
        }
    }

    /// What [`compact_with_a_substituted_terminal`] observed.
    struct SubstitutedCall {
        /// The call's response.
        response: Value,
        /// The registry's floor after the call.
        registry: Option<u64>,
        /// The seat's threshold after the call.
        seat: Option<u64>,
        /// What a second, ordinary call right after it answered.
        second: Value,
    }

    /// One compaction call (floor 256) on a seeded member whose maintenance
    /// turn's terminal the call reads as `substitute` of the real one, and a
    /// second, ordinary call right after it. The registry's floor and the
    /// seat's threshold are read between the two.
    async fn compact_with_a_substituted_terminal(
        mob_id: &str,
        substitute: SubstituteTerminal,
    ) -> SubstitutedCall {
        let harness = operator_verb_harness("worker:main", mob_id).await;
        let fat = "seeded transcript ballast ".repeat(160);
        for turn in 0..4 {
            harness.run_turn(format!("turn {turn}: {fat}")).await;
        }
        let operation = CompactOperation {
            ctx: harness.identity_ctx(),
            identity: harness.identity.clone(),
            expected_alias: None,
            observer: Arc::new(SubstitutedTerminalObserver {
                inner: meerkat_mob::MobSessionService::acquire_runtime_adapter(
                    harness.concrete.as_ref(),
                    None,
                )
                .expect("acquire the operator fixture runtime owner")
                .expect("persistent owner"),
                substitute,
            }),
            admission: Arc::new(IdentityCompactionAdmission),
            floors: harness.floors.clone(),
            floor: NonZeroU64::new(256).expect("floor"),
            timeout_ms: 30_000,
            response_id: serde_json::json!(1),
            operation_id: meerkat_core::SessionId::new().to_string(),
        };
        let (sender, _receiver) = tokio::sync::oneshot::channel();
        let runtime = harness.identity_runtime.clone();
        let response = runtime
            .run_tracked_foreground(async move { Ok(operation.run(sender).await) })
            .await
            .expect("the owned operation answers");
        let response = serde_json::to_value(response).expect("a json-rpc response");
        let registry = harness.floors.get(&harness.identity).map(NonZeroU64::get);
        let seat = harness.seat_threshold().await;
        let second = rpc(
            &harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias,
                "floor_tokens": 256,
                "timeout_ms": 30_000,
            }),
        )
        .await;
        harness.teardown().await;
        SubstitutedCall {
            response,
            registry,
            seat,
            second,
        }
    }

    /// A definite terminal of the maintenance input that is not its
    /// completion (abandoned, or consumed with no result) is answered as an
    /// error with the profile restored, like the failed terminal of the rows
    /// above: the input ended for good, so nothing of it runs on the
    /// rebuilt member. A second call right after it is taken.
    ///
    /// RED before the call restored the profile on a definite terminal: each
    /// class answered stage `terminal` and left the floor (256).
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_restores_the_profile_on_each_definite_terminal() {
        let classes: [SubstitutedClass; 2] = [
            ("abandoned", "operator-definite-abandoned", |_| {
                meerkat_runtime::CompletionOutcome::Abandoned {
                    reason: "substituted".to_string(),
                    error: meerkat_core::event::TurnErrorMetadata::runtime_apply_failure(
                        "substituted",
                    ),
                }
            }),
            (
                "completed_without_result",
                "operator-definite-without-result",
                |_| meerkat_runtime::CompletionOutcome::CompletedWithoutResult,
            ),
        ];
        for (class, mob_id, substitute) in classes {
            let call = compact_with_a_substituted_terminal(mob_id, substitute).await;
            let data = &call.response["error"]["data"];
            assert_eq!(
                (
                    data["kind"].as_str(),
                    data["completion_type"].as_str(),
                    data["stage"].as_str(),
                    call.registry,
                    call.seat,
                    call.second["error"]["data"]["kind"].as_str() == Some("compact_member_busy"),
                ),
                (
                    Some("compact_member_completion_failed"),
                    Some(class),
                    Some("profile_restored"),
                    None,
                    None,
                    false,
                ),
                "(kind, completion type, stage, the registry's floor, the seat's threshold, a \
                 second call is refused busy): {:#}; the second call: {:#}",
                call.response,
                call.second
            );
        }
    }

    /// A terminal that is not definite still restores nothing: the answer
    /// is the error at stage `terminal`, the call's registry entry stays,
    /// the member's seat keeps the floor, and a second call is refused busy
    /// at its admission for that entry. Nothing proves the maintenance
    /// input ended for good on the captured session, so a rebuild, the
    /// second call's included, could act under work that still runs or runs
    /// again. Both answers are given while the threshold is on the member,
    /// and both end with the words that say so.
    ///
    /// RED when either answer names no threshold: the seat reads 256 after
    /// an answer that says only that the profile was not restored, and
    /// after a busy answer that says only that a floor remains unsettled.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_restores_nothing_on_each_terminal_that_is_not_definite() {
        let classes: [SubstitutedClass; 6] = [
            (
                "wrong_session",
                "operator-indefinite-session",
                |terminal| match terminal {
                    meerkat_runtime::CompletionOutcome::Completed(mut result) => {
                        result.session_id = meerkat_core::SessionId::new();
                        meerkat_runtime::CompletionOutcome::Completed(result)
                    }
                    other => panic!("the seeded maintenance turn completes: {other:?}"),
                },
            ),
            ("callback_pending", "operator-indefinite-callback", |_| {
                meerkat_runtime::CompletionOutcome::CallbackPending {
                    tool_use_id: "call-1".to_string(),
                    tool_name: "probe".to_string(),
                    args: serde_json::json!({}),
                    dedupe_key: None,
                }
            }),
            (
                "callback_batch_pending",
                "operator-indefinite-callbacks",
                |_| meerkat_runtime::CompletionOutcome::CallbackBatchPending {
                    pending_tool_calls: Vec::new(),
                },
            ),
            (
                "completed_with_finalization_failure",
                "operator-indefinite-finalization",
                |_| meerkat_runtime::CompletionOutcome::CompletedWithFinalizationFailure {
                    error: meerkat_core::event::TurnErrorMetadata::runtime_apply_failure(
                        "substituted",
                    ),
                },
            ),
            (
                "runtime_terminated",
                "operator-indefinite-terminated",
                |_| meerkat_runtime::CompletionOutcome::RuntimeTerminated {
                    reason: "substituted".to_string(),
                    error: meerkat_core::event::TurnErrorMetadata::runtime_apply_failure(
                        "substituted",
                    ),
                },
            ),
            ("outcome_unknown", "operator-indefinite-unknown", |_| {
                meerkat_runtime::CompletionOutcome::OutcomeUnknown {
                    run_id: meerkat_core::lifecycle::RunId::new(),
                }
            }),
        ];
        for (class, mob_id, substitute) in classes {
            let call = compact_with_a_substituted_terminal(mob_id, substitute).await;
            let data = &call.response["error"]["data"];
            let second = &call.second["error"];
            assert_eq!(
                (
                    data["kind"].as_str(),
                    data["completion_type"].as_str(),
                    data["stage"].as_str(),
                    call.response["error"]["message"]
                        .as_str()
                        .is_some_and(|message| message.ends_with(THRESHOLD_MAY_REMAIN)),
                    call.registry,
                    call.seat,
                    second["data"]["kind"].as_str(),
                    second["data"]["stage"].as_str(),
                    second["message"].as_str(),
                ),
                (
                    Some("compact_member_completion_failed"),
                    Some(class),
                    Some("terminal"),
                    true,
                    Some(256),
                    Some(256),
                    Some("compact_member_busy"),
                    Some("admission"),
                    Some(
                        "a prior compaction floor remains unsettled; the temporary threshold may \
                         still be on the member"
                    ),
                ),
                "(kind, completion type, stage, whether the answer ends with the words that the \
                 threshold may still be on the member, the registry's floor, the seat's \
                 threshold, the second call's kind, stage and message): {:#}; the second call: \
                 {:#}",
                call.response,
                call.second
            );
        }
    }

    /// A definite failed terminal whose restoring rebuild fails: here the
    /// host refuses the build the rebuild composes. The call answers the
    /// rebuild's failure at stage `profile_restore`, with the terminal's
    /// class and typed error, and says the temporary threshold may still be
    /// on the member. Here it is: the member is the same member on the same
    /// session, and its seat and the registry keep the floor. The registry
    /// entry owes the removal, which the next call for the identity asks
    /// for first: while the host still refuses, that call answers busy and
    /// says the threshold may still be on the member, with the seat and the
    /// entry as they were; once the host composes builds again, a call
    /// takes the earlier threshold off and goes on as an ordinary call
    /// (here its own maintenance turn fails too, and it restores the
    /// profile), after which nothing is left.
    ///
    /// Through 0.9.22 the kept entry answered every later call busy until
    /// the process restarted: at the commit before this change the row
    /// passed with the second call's kind `compact_member_busy`.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_whose_restoring_rebuild_fails_answers_it_with_the_terminals_class() {
        const MAY_STILL_BE_ON: &str = "the temporary threshold may still be on the member";
        let harness = held_compaction_harness("operator-restore-refused").await;
        harness.fail_maintenance.store(true, Ordering::SeqCst);
        let caller = start_held_compaction_with_timeout(&harness, 30_000);
        wait_for_held_compaction(&harness).await;
        let before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        // The first rebuild is done and the maintenance turn is held: from
        // here the host refuses every build, the restoring rebuild's too.
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(RefusesBuilds)
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;
        release_compaction_and_join(&harness).await;
        let response = caller.await.expect("caller result");
        let after = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        let registry = harness.floors.get(&harness.identity).map(NonZeroU64::get);
        let seat = harness.seat_threshold().await;
        let call_again = || {
            rpc(
                &harness,
                "meta/compact_member",
                serde_json::json!({
                    "identity": harness.member_alias,
                    "floor_tokens": 256,
                    "timeout_ms": 30_000,
                }),
            )
        };
        let refused_again = call_again().await;
        let registry_still = harness.floors.get(&harness.identity).map(NonZeroU64::get);
        let seat_still = harness.seat_threshold().await;
        harness.identity_runtime.set_agent_customizer(None).await;
        let second = call_again().await;
        let data = &response["error"]["data"];
        assert_eq!(
            (
                data["kind"].as_str(),
                data["completion_type"].as_str(),
                data["stage"].as_str(),
                data["error"]["kind"].as_str(),
                response["error"]["message"]
                    .as_str()
                    .is_some_and(|message| {
                        message.contains("exact input ended as abandoned_with_error")
                            && message.contains(MAY_STILL_BE_ON)
                    }),
                registry,
                seat,
                after.agent_runtime_id == before.agent_runtime_id,
                after.session_id == before.session_id,
            ),
            (
                Some("compact_member_rebuild_failed"),
                Some("abandoned_with_error"),
                Some("profile_restore"),
                Some("llm_failure"),
                true,
                Some(256),
                Some(256),
                true,
                true,
            ),
            "(kind, completion type, stage, the typed error's kind, the message names the \
             terminal and the threshold, the registry's floor, the seat's threshold, the same \
             member, the same session): {response:#}"
        );
        assert_eq!(
            (
                refused_again["error"]["data"]["kind"].as_str(),
                refused_again["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains(MAY_STILL_BE_ON)),
                registry_still,
                seat_still,
            ),
            (Some("compact_member_busy"), true, Some(256), Some(256)),
            "a later call while the host still refuses: (kind, whether the answer says the \
             threshold may still be on the member, the registry's floor, the seat's threshold): \
             {refused_again:#}"
        );
        assert_eq!(
            (
                second["error"]["data"]["kind"].as_str(),
                second["error"]["data"]["stage"].as_str(),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (
                Some("compact_member_completion_failed"),
                Some("profile_restored"),
                None,
                None,
            ),
            "a later call once the host composes builds again is taken, and nothing is left \
             after it: (kind, stage, the registry's floor, the seat's threshold): {second:#}"
        );
        harness.teardown().await;
    }

    /// A call whose maintenance turn completed and whose restoring rebuild
    /// is refused: the host refuses the build the rebuild composes. The
    /// member is the same member on the same session, with the threshold on
    /// its seat, and the call answers the rebuild's failure at stage
    /// `profile_restore`. The answer says the temporary threshold may still
    /// be on the member, as the answer after a failed terminal does, and
    /// the registry entry owes the removal: once the host composes builds
    /// again, the next call takes the threshold off first and completes.
    ///
    /// RED when only the answer after a failed terminal names the
    /// threshold: after a turn that completed, the message is the rebuild's
    /// failure alone while the seat reads 256.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_that_compacted_and_cannot_restore_says_the_threshold_may_remain() {
        let harness = held_compaction_harness("operator-restore-refused-completed").await;
        let caller = start_held_compaction_with_timeout(&harness, 30_000);
        wait_for_held_compaction(&harness).await;
        let before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        // The first rebuild is done and the maintenance turn is held: from
        // here the host refuses every build, the restoring rebuild's too.
        harness
            .identity_runtime
            .set_agent_customizer(Some(Arc::new(RefusesBuilds)
                as Arc<dyn crate::identity_first::contracts::AgentCustomizer>))
            .await;
        release_compaction_and_join(&harness).await;
        let response = caller.await.expect("caller result");
        let after = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        let data = &response["error"]["data"];
        assert_eq!(
            (
                data["kind"].as_str(),
                data["stage"].as_str(),
                data["completion_type"].as_str(),
                response["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message
                        .contains("the temporary threshold may still be on the member")),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
                after.agent_runtime_id == before.agent_runtime_id,
                after.session_id == before.session_id,
            ),
            (
                Some("compact_member_rebuild_failed"),
                Some("profile_restore"),
                None,
                true,
                Some(256),
                Some(256),
                true,
                true,
            ),
            "(kind, stage, completion type, whether the answer says the threshold may still be \
             on the member, the registry's floor, the seat's threshold, the same member, the \
             same session): {response:#}"
        );

        harness.identity_runtime.set_agent_customizer(None).await;
        let later = compact_with_a_low_floor(&harness).await;
        assert_eq!(
            (
                later["error"].is_null(),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (true, None, None),
            "once the host composes builds again, the next call takes the earlier threshold \
             off and completes: (no error, the registry's floor, the seat's threshold): \
             {later:#}"
        );
        harness.teardown().await;
    }

    /// A reader of the maintenance turn's end that, once the turn has
    /// ended, takes every place the mob's session service has before it
    /// tells the call: the wake of the call's restoring rebuild then finds
    /// no place, after the step that seats the member at its original
    /// threshold was taken.
    struct TakesEveryPlaceAtTheTerminal {
        inner: Arc<meerkat_runtime::MeerkatMachine>,
        harness: Arc<OperatorVerbHarness>,
        places: tokio::sync::Mutex<Vec<meerkat_session::RuntimeContextAdmissionGuard>>,
    }

    #[async_trait::async_trait]
    impl CompactCompletionObserver for TakesEveryPlaceAtTheTerminal {
        async fn observe(
            &self,
            session_id: &meerkat_core::SessionId,
            key: &str,
            input_id: &mut Option<meerkat_core::lifecycle::InputId>,
        ) -> Result<Option<meerkat_runtime::CompletionOutcome>, meerkat_runtime::RuntimeDriverError>
        {
            let outcome =
                CompactCompletionObserver::observe(self.inner.as_ref(), session_id, key, input_id)
                    .await?;
            if outcome.is_some() {
                let mut places = self.places.lock().await;
                if places.is_empty() {
                    *places = take_every_session_place(&self.harness).await;
                }
            }
            Ok(outcome)
        }
    }

    /// A definite failed terminal whose restoring rebuild seats the member
    /// at its original threshold and then cannot wake it: every place the
    /// mob's session service has is taken once the maintenance turn has
    /// ended. The call answers the rebuild's failure at stage
    /// `profile_restore` with the terminal's class. The threshold is off:
    /// the registry entry is gone and the seat carries none, so the answer
    /// does not say that it may still be on the member, and with a place
    /// for the wake the next call is taken at once and completes.
    ///
    /// RED when every failed restoring rebuild is answered as a threshold
    /// that may remain: the message names a threshold no seat carries.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_whose_restoring_wake_fails_does_not_say_the_threshold_remains() {
        let harness =
            Arc::new(operator_verb_harness("worker:main", "operator-restore-wake-refused").await);
        seed_a_long_conversation(&harness).await;
        harness.fail_maintenance.store(true, Ordering::SeqCst);
        let session_before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id;
        let inner = meerkat_mob::MobSessionService::acquire_runtime_adapter(
            harness.concrete.as_ref(),
            None,
        )
        .expect("acquire the operator fixture runtime owner")
        .expect("persistent owner");
        let observer = Arc::new(TakesEveryPlaceAtTheTerminal {
            inner,
            harness: Arc::clone(&harness),
            places: tokio::sync::Mutex::new(Vec::new()),
        });
        let operation = CompactOperation {
            ctx: harness.identity_ctx(),
            identity: harness.identity.clone(),
            expected_alias: None,
            observer: Arc::clone(&observer) as Arc<dyn CompactCompletionObserver>,
            admission: Arc::new(IdentityCompactionAdmission),
            floors: harness.floors.clone(),
            floor: NonZeroU64::new(256).expect("floor"),
            timeout_ms: 30_000,
            response_id: serde_json::json!(1),
            operation_id: meerkat_core::SessionId::new().to_string(),
        };
        let (sender, _early) = tokio::sync::oneshot::channel();

        let response = harness
            .identity_runtime
            .run_tracked_foreground(async move { Ok(operation.run(sender).await) })
            .await
            .expect("the call answers");

        let places_taken = observer.places.lock().await.len();
        let error = response.error.expect("the call answers a failure");
        let message = error.message.clone();
        let data = error.data.expect("the failure's data");
        assert_eq!(
            (
                data["kind"].as_str(),
                data["stage"].as_str(),
                data["completion_type"].as_str(),
                message.contains("the temporary threshold may still be on the member"),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
                harness
                    .identity_runtime
                    .status(&harness.identity)
                    .await
                    .expect("the identity's status")
                    .session_id
                    == session_before,
            ),
            (
                Some("compact_member_rebuild_failed"),
                Some("profile_restore"),
                Some("abandoned_with_error"),
                false,
                None,
                None,
                true,
            ),
            "(kind, stage, completion type, whether the answer says a threshold may still be on \
             the member, the registry's floor, the seat's threshold, the same session), with \
             {places_taken} places taken: {message}"
        );

        observer.places.lock().await.clear();
        harness.fail_maintenance.store(false, Ordering::SeqCst);
        let later = compact_with_a_low_floor(&harness).await;
        assert_eq!(
            (
                later["error"].is_null(),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (true, None, None),
            "with a place for the wake, the next call is taken at once and completes: (no \
             error, the registry's floor, the seat's threshold): {later:#}"
        );
        harness.teardown().await;
    }

    /// The identity pairs Core's roster holds wired, either directed half,
    /// read off the roster itself through each member's `agent_identity`
    /// label.
    async fn wired_identity_pairs(
        harness: &OperatorVerbHarness,
    ) -> std::collections::BTreeSet<(AgentIdentity, AgentIdentity)> {
        let members = harness
            .runtime
            .mob_handle()
            .list_members_including_retiring()
            .await;
        let identity_of: std::collections::BTreeMap<String, AgentIdentity> = members
            .iter()
            .filter_map(|member| {
                let label = member.labels.get("agent_identity")?;
                let identity = AgentIdentity::parse(label).expect("an identity label");
                Some((member.agent_identity.to_string(), identity))
            })
            .collect();
        members
            .iter()
            .flat_map(|member| {
                let identity_of = &identity_of;
                member.wired_to.iter().filter_map(move |peer| {
                    let a = identity_of.get(&member.agent_identity.to_string())?;
                    let b = identity_of.get(&peer.to_string())?;
                    Some(if a <= b {
                        (a.clone(), b.clone())
                    } else {
                        (b.clone(), a.clone())
                    })
                })
            })
            .collect()
    }

    /// Each in-place rebuild of `meta/compact_member` retires the member, and
    /// Core's retirement ends every edge of the member it retires. The
    /// rebuild wires the identity's managed edges again itself, as a respawn
    /// does: right after the verb, with no roster refresh, Core's roster
    /// holds the member's managed edge to its peer.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_wires_the_identitys_managed_edges_again() {
        let harness = operator_verb_harness("worker:main", "operator-compact-edges").await;

        // A peer identity, a member of the same mob the way the harness makes
        // its own member, and a managed edge between the two, wired.
        let peer_name = "worker:peer";
        let peer = AgentIdentity::parse(peer_name).expect("peer identity");
        let peer_roster_identity = crate::member_comms_id::mob_member_id(peer_name);
        let handle = harness.runtime.mob_handle();
        handle
            .ensure_member(
                meerkat_mob::SpawnMemberSpec::new(
                    meerkat_mob::ProfileName::from("worker"),
                    peer_roster_identity.clone(),
                )
                .with_labels(std::collections::BTreeMap::from([(
                    "agent_identity".to_string(),
                    peer_name.to_string(),
                )])),
            )
            .await
            .expect("spawn the peer member");
        handle
            .wait_for_members_kickoff_complete(
                std::slice::from_ref(&peer_roster_identity),
                // A settle bound only: the assertions below check state, not elapsed time.
                Some(Duration::from_secs(30)),
            )
            .await
            .expect("peer kickoff settled");
        harness
            .identity_runtime
            .register(worker_spec(&peer))
            .await
            .expect("the identity registers");
        let edges = vec![
            crate::identity_first::ManagedPeerEdge::new(harness.identity.clone(), peer)
                .expect("a managed edge"),
        ];
        harness
            .identity_runtime
            .set_desired_peer_edges(edges.clone())
            .await;
        harness
            .identity_runtime
            .reconcile_managed_peer_edges(&edges)
            .await
            .expect("wire the managed edge");
        // A managed edge holds its endpoints in order, as the pairs read do.
        let wired =
            std::collections::BTreeSet::from([(edges[0].a().clone(), edges[0].b().clone())]);
        assert_eq!(
            wired_identity_pairs(&harness).await,
            wired,
            "the reconcile wires the managed edge"
        );

        // The seed of the compaction row above: past the floor and the
        // recent-turn budget.
        let fat = "seeded transcript ballast ".repeat(160);
        for turn in 0..8 {
            harness.run_turn(format!("turn {turn}: {fat}")).await;
        }
        let response = rpc(
            &harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias,
                "floor_tokens": 256,
                "timeout_ms": 30_000,
            }),
        )
        .await;
        assert!(
            response["error"].is_null(),
            "compact_member must succeed: {response:#?}"
        );
        assert_eq!(
            wired_identity_pairs(&harness).await,
            wired,
            "the rebuilds wire the identity's managed edge again, with no roster refresh"
        );

        harness.teardown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn autonomous_compaction_exact_input_completion_survives_observation_timeout() {
        use meerkat_runtime::SessionServiceRuntimeExt;

        let harness = operator_verb_harness("worker:main", "operator-exact-input").await;
        let completion_runtime = meerkat_mob::MobSessionService::acquire_runtime_adapter(
            harness.concrete.as_ref(),
            None,
        )
        .expect("acquire the operator fixture runtime owner")
        .expect("persistent service runtime adapter");
        assert!(completion_runtime.shares_runtime_execution_owner_with(&harness.adapter));
        let configured_observer = harness
            .runtime
            .mob_runtime()
            .committed_boundary_recoverer()
            .expect("concrete owner")
            .runtime_completion_observer()
            .expect("owner observer");
        assert!(
            configured_observer.shares_runtime_execution_owner_with(&completion_runtime),
            "operator observer must use the concrete service's acquired runtime owner"
        );
        let fat = "seeded transcript ballast ".repeat(160);
        for turn in 0..4 {
            harness.run_turn(format!("turn {turn}: {fat}")).await;
        }
        let ctx = harness.identity_ctx();
        let spec = harness
            .identity_runtime
            .roster_inspect()
            .await
            .expect("roster inspect")
            .remove(&harness.identity)
            .expect("registered spec")
            .0;
        harness.floors.set(
            &harness.identity,
            NonZeroU64::new(256).expect("positive floor"),
        );
        harness
            .wait_for_runtime_settled("the seed turns before the floor install's retire")
            .await;
        let session_id =
            rebuild_member_for_fresh_build(&ctx, &harness.identity, None, spec.clone())
                .await
                .expect("install floor");
        let member_id = meerkat_mob::AgentIdentity::from(
            crate::member_comms_id::mob_member_id_str(harness.identity.as_str()).into_owned(),
        );
        let handle = harness.runtime.mob_handle();
        let member = handle
            .get_member(&member_id)
            .await
            .expect("read member")
            .expect("member present");
        assert_eq!(
            member.runtime_mode,
            meerkat_mob::MobRuntimeMode::AutonomousHost
        );
        let runtime_id = member.agent_runtime_id.clone();
        let fence = member.fence_token;
        let correlation = meerkat_core::SessionId::new().to_string();
        let key = format!("meta-compact-proof:{correlation}");
        let delivery = meerkat_mob::store::MobDeliveryIdentity::new(&key, &correlation)
            .expect("caller-owned delivery identity");
        harness.gate_armed.store(true, Ordering::SeqCst);
        handle
            .submit_work_with_mode_and_delivery_identity(
                runtime_id.clone(),
                fence,
                meerkat_mob::WorkSpec::new(EXACT_INPUT_WORK, meerkat_mob::WorkOrigin::Internal),
                meerkat_core::types::HandlingMode::Queue,
                delivery,
            )
            .await
            .expect("one autonomous ingress admission");
        let input = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(input) = completion_runtime
                    .input_state_by_idempotency_key(&session_id, &key)
                    .await
                    .expect("owner admission read")
                {
                    break input.state.input_id;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("exact key resolves within backstop");
        assert!(
            completion_runtime
                .input_state_by_idempotency_key(&session_id, "unrelated-operation")
                .await
                .expect("unrelated key read")
                .is_none()
        );
        let completion = async {
            loop {
                if let Some(completion) = completion_runtime
                    .input_terminal_completion(&session_id, &input)
                    .await
                    .expect("exact rich terminal read")
                {
                    break completion;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::pin!(completion);
        assert!(
            tokio::time::timeout(Duration::from_millis(1), &mut completion)
                .await
                .is_err(),
            "admission alone cannot complete a held input"
        );
        harness.gate_armed.store(false, Ordering::SeqCst);
        harness.release.notify_one();
        let outcome = tokio::time::timeout(Duration::from_secs(30), &mut completion).await;
        if outcome.is_err() {
            let state = completion_runtime
                .input_state(&session_id, &input)
                .await
                .expect("exact input diagnostic");
            eprintln!(
                "exact input timeout: key={key} input={input:?} state={state:?} in_call={}",
                harness.in_call.load(Ordering::SeqCst),
            );
        }
        let outcome = outcome.expect("original input completion within backstop");
        match outcome {
            meerkat_runtime::CompletionOutcome::Completed(result) => {
                assert_eq!(result.session_id, session_id);
            }
            other => panic!("expected exact successful terminal, got {other:?}"),
        }
        harness.floors.clear(&harness.identity);
        harness
            .wait_for_runtime_settled("the exact input's run before the restore's retire")
            .await;
        let restored = rebuild_member_for_fresh_build(&ctx, &harness.identity, None, spec)
            .await
            .expect("restore only after rich exact input completion");
        assert_eq!(restored, session_id);
        // The baseline is taken after the turn before it, named: the exact
        // input's turn, whose completion the test read on the runtime's
        // terminal record, which leads the durable transcript.
        harness.wait_for_durable_turn(EXACT_INPUT_WORK).await;
        let before = harness.settled_transcript_count().await;
        harness.run_turn("post-exact-input probe".to_string()).await;
        crate::test_wait::poll_until(
            "member accepts durable work after exact input settlement",
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || harness.transcript_facts().await.0 > before,
        )
        .await;
        harness.teardown().await;
    }

    async fn held_compaction_harness(name: &str) -> Arc<OperatorVerbHarness> {
        let harness = Arc::new(operator_verb_harness("worker:main", name).await);
        let fat = "seeded transcript ballast ".repeat(160);
        for turn in 0..4 {
            harness.run_turn(format!("turn {turn}: {fat}")).await;
        }
        harness.maintenance_only.store(true, Ordering::SeqCst);
        harness.gate_armed.store(true, Ordering::SeqCst);
        harness
    }

    fn start_held_compaction(harness: &Arc<OperatorVerbHarness>) -> tokio::task::JoinHandle<Value> {
        start_held_compaction_with_timeout(harness, 1)
    }

    /// [`start_held_compaction`] with the call's own `timeout_ms`.
    fn start_held_compaction_with_timeout(
        harness: &Arc<OperatorVerbHarness>,
        timeout_ms: u64,
    ) -> tokio::task::JoinHandle<Value> {
        let harness = Arc::clone(harness);
        tokio::spawn(async move {
            rpc(
                &harness,
                "meta/compact_member",
                serde_json::json!({
                    "identity": harness.member_alias,
                    "floor_tokens": 256,
                    "timeout_ms": timeout_ms,
                }),
            )
            .await
        })
    }

    async fn wait_for_held_compaction(harness: &OperatorVerbHarness) {
        crate::test_wait::poll_until(
            "maintenance LLM holds the admitted compaction",
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || harness.in_call.load(Ordering::SeqCst),
        )
        .await;
    }

    async fn release_compaction_and_join(harness: &OperatorVerbHarness) {
        harness.gate_armed.store(false, Ordering::SeqCst);
        harness.release.notify_one();
        tokio::time::timeout(
            Duration::from_secs(30),
            harness.identity_runtime.join_foreground_operations(),
        )
        .await
        .expect("owned compaction cleanup finishes");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_secondary_timeout_retains_owner_without_retire_or_second_send() {
        let harness = held_compaction_harness("operator-secondary-timeout").await;
        let caller = start_held_compaction(&harness);
        wait_for_held_compaction(&harness).await;
        let before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        let response = tokio::time::timeout(Duration::from_secs(15), caller)
            .await
            .expect("secondary observation is bounded")
            .expect("caller task");
        assert_eq!(response["error"]["data"]["kind"], "compact_member_timeout");
        assert_eq!(response["error"]["data"]["stage"], "terminal_pending");
        // The early answer is the only one the caller gets, and it is given
        // while the threshold is on the member: it says so.
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.ends_with(THRESHOLD_MAY_REMAIN)),
            "the pending answer ends with the words that the threshold may still be on the \
             member: {response:#}"
        );
        assert!(response["result"].is_null());
        assert!(harness.floors.get(&harness.identity).is_some());
        assert!(harness.in_call.load(Ordering::SeqCst));
        let after = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        assert_eq!(
            after.state,
            crate::identity_first::IdentityLifecycleState::Active
        );
        assert_eq!(after.session_id, before.session_id);
        assert_eq!(after.agent_runtime_id, before.agent_runtime_id);
        let concurrent = rpc(
            &harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias, "timeout_ms": 1,
            }),
        )
        .await;
        assert_eq!(concurrent["error"]["data"]["kind"], "compact_member_busy");
        release_compaction_and_join(&harness).await;
        assert!(harness.floors.get(&harness.identity).is_none());
        let settled = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("settled");
        assert_eq!(
            settled.state,
            crate::identity_first::IdentityLifecycleState::Active
        );
        assert_eq!(settled.session_id, before.session_id);
        harness
            .run_exact_probe("after pending-owner settlement")
            .await;
        harness.teardown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_caller_drop_keeps_exact_completion_and_profile_cleanup_owned() {
        let harness = held_compaction_harness("operator-caller-drop").await;
        let caller = start_held_compaction(&harness);
        wait_for_held_compaction(&harness).await;
        let original = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        caller.abort();
        assert!(caller.await.expect_err("caller cancelled").is_cancelled());
        assert!(harness.floors.get(&harness.identity).is_some());
        release_compaction_and_join(&harness).await;
        assert!(harness.floors.get(&harness.identity).is_none());
        let restored = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("restored");
        assert_eq!(restored.session_id, original.session_id);
        assert_eq!(
            restored.state,
            crate::identity_first::IdentityLifecycleState::Active
        );
        harness.run_exact_probe("after caller dropped").await;
        harness.teardown().await;
    }

    /// A maintenance turn that ends in a definite failure (its provider
    /// call failed for good) is answered as that failure, typed, with the
    /// profile restored: the member is rebuilt on its session without the
    /// floor, and the call's registry entry is gone.
    ///
    /// RED before the call restored the profile on a definite failed
    /// terminal: the registry kept the entry and the member was not rebuilt.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_failed_exact_terminal_restores_the_profile_before_answering() {
        let harness = held_compaction_harness("operator-terminal-failure").await;
        harness.fail_maintenance.store(true, Ordering::SeqCst);
        let caller = start_held_compaction(&harness);
        wait_for_held_compaction(&harness).await;
        let before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        release_compaction_and_join(&harness).await;
        let response = caller.await.expect("caller result");
        assert!(response["result"].is_null());
        let after = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        let data = &response["error"]["data"];
        assert_eq!(
            (
                data["kind"].as_str(),
                data["completion_type"].as_str(),
                data["stage"].as_str(),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
                after.agent_runtime_id != before.agent_runtime_id,
            ),
            (
                Some("compact_member_completion_failed"),
                Some("abandoned_with_error"),
                Some("profile_restored"),
                None,
                None,
                true,
            ),
            "(kind, completion type, stage, the registry's floor, the seat's threshold, the \
             member was rebuilt): {response:#}"
        );
        assert_eq!(after.session_id, before.session_id);
        // The maintenance input stays in the conversation, and the scripted
        // client fails every request that carries it while the flag is set.
        harness.fail_maintenance.store(false, Ordering::SeqCst);
        harness
            .run_exact_probe("after the failed maintenance turn")
            .await;
        harness.teardown().await;
    }

    /// A maintenance turn an operator cancels ends in the cancellation
    /// terminal, which is definite: the call answers it, typed, with the
    /// profile restored.
    ///
    /// RED before the call restored the profile on a definite terminal: the
    /// answer's stage was `terminal`, and the floor stayed on the member.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_cancelled_exact_terminal_restores_the_profile_before_answering() {
        let harness = held_compaction_harness("operator-terminal-cancelled").await;
        let caller = start_held_compaction_with_timeout(&harness, 30_000);
        wait_for_held_compaction(&harness).await;
        let before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        harness
            .runtime
            .mob_handle()
            .force_cancel_member(meerkat_mob::AgentIdentity::from(
                crate::member_comms_id::mob_member_id_str(harness.identity.as_str()).into_owned(),
            ))
            .await
            .expect("the held maintenance turn is cancelled");
        release_compaction_and_join(&harness).await;
        let response = caller.await.expect("caller result");
        let after = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        let data = &response["error"]["data"];
        assert_eq!(
            (
                data["kind"].as_str(),
                data["completion_type"].as_str(),
                data["stage"].as_str(),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (
                Some("compact_member_completion_failed"),
                Some("cancelled"),
                Some("profile_restored"),
                None,
                None,
            ),
            "(kind, completion type, stage, the registry's floor, the seat's threshold): \
             {response:#}"
        );
        assert_eq!(after.session_id, before.session_id);
        harness
            .run_exact_probe("after the cancelled maintenance turn")
            .await;
        harness.teardown().await;
    }

    /// Meta's retire is Core's release, which keeps the incarnation and
    /// closes only for a quiescent member: while the compaction's maintenance
    /// turn is held, the retire is refused, retryable, and changes nothing. A
    /// reset ends the incarnation the compaction runs on (Core's rotation
    /// retires it and seats the next generation on a fresh session), and the
    /// superseded compaction answers typed, restores no build and revives
    /// nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_superseded_incarnation_cannot_restore_or_revive_retired_member() {
        let harness = held_compaction_harness("operator-superseded").await;
        // A deadline the row never reaches: only the supersession answers.
        let caller = start_held_compaction_with_timeout(&harness, 60_000);
        wait_for_held_compaction(&harness).await;
        let held = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("held");
        let refused = harness
            .identity_runtime
            .retire_tracked(&harness.identity)
            .await;
        assert!(
            matches!(
                &refused,
                Err(crate::identity_first::IdentityRuntimeError::IdentityWakeRetryable { .. })
            ),
            "a retire is refused, retryable, while the maintenance turn runs: {refused:?}"
        );
        let unchanged = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        assert_eq!(unchanged.session_id, held.session_id);
        assert_eq!(unchanged.agent_runtime_id, held.agent_runtime_id);
        assert!(
            harness.floors.get(&harness.identity).is_some(),
            "the refused retire left the compaction's floor in place"
        );
        harness
            .identity_runtime
            .reset_tracked(&harness.identity)
            .await
            .expect("a reset ends the compaction's incarnation");
        let reset = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("reset");
        assert_ne!(
            reset.session_id, held.session_id,
            "the reset's fresh session"
        );
        // The compaction answers while its maintenance turn is still held:
        // the answer comes from the incarnation change, never from a
        // terminal the release produced.
        crate::test_wait::poll_until(
            "the superseded compaction answers before its turn is released",
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || caller.is_finished(),
        )
        .await;
        release_compaction_and_join(&harness).await;
        let response = caller.await.expect("caller");
        assert_eq!(
            response["error"]["data"]["kind"], "compact_member_superseded",
            "{response}"
        );
        let after = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        // The superseded compaction restored no build and revived nothing:
        // its floor is gone, and the identity is on the incarnation the reset
        // left, not on the retired one.
        assert!(harness.floors.get(&harness.identity).is_none());
        assert_eq!(after.session_id, reset.session_id);
        assert_eq!(after.agent_runtime_id, reset.agent_runtime_id);
        harness.teardown().await;
    }

    /// [`held_compaction_harness`] for an identity whose record is its row
    /// in the mob's identity store.
    async fn held_compaction_harness_of_a_row(name: &str) -> Arc<OperatorVerbHarness> {
        let harness = Arc::new(operator_verb_harness_of_a_row("keeper", name).await);
        let fat = "seeded transcript ballast ".repeat(160);
        for turn in 0..4 {
            harness.run_turn(format!("turn {turn}: {fat}")).await;
        }
        harness.maintenance_only.store(true, Ordering::SeqCst);
        harness.gate_armed.store(true, Ordering::SeqCst);
        harness
    }

    /// A compaction whose member is replaced by its successor on the same
    /// session while the maintenance turn runs: a respawn of an agent
    /// created at run time, whose successor takes the member's own seat,
    /// threshold included. The respawn ends the held turn, so the call ends
    /// in one of two ways, by what it reads first: superseded at stage
    /// `terminal` (the member changed), or, with the ended turn read
    /// first, its restoring rebuild refused for the member it no longer
    /// owns (stage `profile_restore`). Either way it rebuilds nothing, as
    /// before; the threshold its first rebuild seated is on the
    /// successor's seat, so the answer says it may still be on the member,
    /// and the registry entry is kept with the removal owed. The next call
    /// for the identity takes it off first and completes.
    ///
    /// RED when a call that ends this way forgets its entry whatever
    /// member Core holds: the entry is gone while the seat reads 256, and
    /// the superseded answer names no threshold.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_superseded_on_its_own_session_says_the_threshold_may_remain() {
        let harness = held_compaction_harness_of_a_row("operator-superseded-same-session").await;
        // A deadline the row never reaches: only the supersession answers.
        let caller = start_held_compaction_with_timeout(&harness, 60_000);
        wait_for_held_compaction(&harness).await;
        let held = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("held");
        harness
            .identity_runtime
            .respawn_tracked(&harness.identity)
            .await
            .expect("a respawn seats the member's successor on its session");
        crate::test_wait::poll_until(
            "the superseded compaction answers before its turn is released",
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || caller.is_finished(),
        )
        .await;
        release_compaction_and_join(&harness).await;
        let response = caller.await.expect("caller");
        let respawned = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        let data = &response["error"]["data"];
        assert!(
            matches!(
                (data["kind"].as_str(), data["stage"].as_str()),
                (Some("compact_member_superseded"), Some("terminal"))
                    | (
                        Some("compact_member_rebuild_failed"),
                        Some("profile_restore")
                    )
            ),
            "the call ends superseded, or with its restoring rebuild refused: {response:#}"
        );
        assert_eq!(
            (
                response["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message
                        .contains("the temporary threshold may still be on the member")),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
                respawned.session_id == held.session_id,
                respawned.agent_runtime_id == held.agent_runtime_id,
            ),
            (true, Some(256), Some(256), true, false),
            "(whether the answer says the threshold may still be on the member, the registry's \
             floor, the seat's threshold, the same session, the same member): {response:#}"
        );

        harness.maintenance_only.store(false, Ordering::SeqCst);
        let later = compact_with_a_low_floor(&harness).await;
        assert_eq!(
            (
                later["error"].is_null(),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
            ),
            (true, None, None),
            "the next call takes the earlier threshold off and completes: (no error, the \
             registry's floor, the seat's threshold): {later:#}"
        );
        harness.teardown().await;
    }

    /// An admission of the maintenance turn that finds its owner replaced:
    /// the identity is reset first, so the turn is refused, for certain, as
    /// superseded.
    struct ResetsBeforeItAdmits {
        runtime: Arc<crate::identity_first::IdentityRuntime>,
    }

    #[async_trait::async_trait]
    impl CompactAdmission for ResetsBeforeItAdmits {
        async fn dispatch(
            &self,
            runtime: &crate::identity_first::IdentityRuntime,
            identity: &AgentIdentity,
            incarnation: &crate::identity_first::runtime::CapturedIncarnation,
            input: &crate::identity_first::DispatchInput,
        ) -> Result<
            crate::identity_first::runtime::DispatchOutcome,
            crate::identity_first::IdentityRuntimeError,
        > {
            self.runtime.reset_tracked(identity).await?;
            IdentityCompactionAdmission
                .dispatch(runtime, identity, incarnation, input)
                .await
        }
    }

    /// `meta/compact_member` whose maintenance turn is not admitted because
    /// a reset replaced the member after the first rebuild: the member Core
    /// holds is a fresh life on another session, seated without the
    /// threshold. The restoring rebuild is refused for the member it no
    /// longer owns, nothing carries the threshold, and the call answers the
    /// refused admission as it always did, with no word of a threshold and
    /// no entry kept.
    ///
    /// RED when every failed restore after a refused admission is answered
    /// as a threshold that may remain: the kind is
    /// `compact_member_rebuild_failed` and the message names a threshold no
    /// member carries.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_whose_owner_was_reset_before_its_turn_answers_the_refused_admission() {
        let harness =
            operator_verb_harness("worker:main", "operator-compact-admission-superseded").await;
        seed_a_long_conversation(&harness).await;
        let session_before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id;
        let observer = meerkat_mob::MobSessionService::acquire_runtime_adapter(
            harness.concrete.as_ref(),
            None,
        )
        .expect("acquire the operator fixture runtime owner")
        .expect("persistent owner");
        let operation = CompactOperation {
            ctx: harness.identity_ctx(),
            identity: harness.identity.clone(),
            expected_alias: None,
            observer,
            admission: Arc::new(ResetsBeforeItAdmits {
                runtime: harness.identity_runtime.clone(),
            }),
            floors: harness.floors.clone(),
            floor: NonZeroU64::new(256).expect("floor"),
            timeout_ms: 30_000,
            response_id: serde_json::json!(1),
            operation_id: meerkat_core::SessionId::new().to_string(),
        };
        let (sender, _early) = tokio::sync::oneshot::channel();

        let response = harness
            .identity_runtime
            .run_tracked_foreground(async move { Ok(operation.run(sender).await) })
            .await
            .expect("the call answers");

        let error = response.error.expect("the call answers a failure");
        let message = error.message.clone();
        let data = error.data.expect("the failure's data");
        assert_eq!(
            (
                data["kind"].as_str(),
                data["stage"].as_str(),
                message.contains("the temporary threshold may still be on the member"),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
                harness
                    .identity_runtime
                    .status(&harness.identity)
                    .await
                    .expect("the identity's status")
                    .session_id
                    == session_before,
            ),
            (
                Some("compact_member_admission_failed"),
                Some("dispatch"),
                false,
                None,
                None,
                false,
            ),
            "(kind, stage, whether the answer says a threshold may still be on the member, the \
             registry's floor, the seat's threshold, the same session): {message}"
        );
        harness.teardown().await;
    }

    /// An admission of the maintenance turn that lands on another session:
    /// the identity is reset first, and the turn is then admitted to the
    /// member the reset seated, whatever incarnation the call captured.
    struct AdmitsOnTheSessionAResetLeft {
        runtime: Arc<crate::identity_first::IdentityRuntime>,
    }

    #[async_trait::async_trait]
    impl CompactAdmission for AdmitsOnTheSessionAResetLeft {
        async fn dispatch(
            &self,
            runtime: &crate::identity_first::IdentityRuntime,
            identity: &AgentIdentity,
            _incarnation: &crate::identity_first::runtime::CapturedIncarnation,
            input: &crate::identity_first::DispatchInput,
        ) -> Result<
            crate::identity_first::runtime::DispatchOutcome,
            crate::identity_first::IdentityRuntimeError,
        > {
            self.runtime.reset_tracked(identity).await?;
            runtime
                .dispatch_with_expected_incarnation(identity, None, None, input)
                .await
        }
    }

    /// `meta/compact_member` whose maintenance turn is admitted on another
    /// session than the one its first rebuild kept: the call answers
    /// superseded at stage `dispatch` and rebuilds nothing. The member Core
    /// holds is the fresh life a reset seated, without the threshold, so the
    /// answer names no threshold and no entry is kept.
    ///
    /// The row pins the stage `dispatch` exit, which decides as the stage
    /// `terminal` exit does. It passes on the commits before too: an
    /// admission cannot be made to answer another session while Core holds
    /// the member on the captured one, so the exit's other answer has no
    /// row here.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_admitted_on_another_session_answers_superseded_at_dispatch() {
        let harness =
            operator_verb_harness("worker:main", "operator-compact-dispatch-superseded").await;
        seed_a_long_conversation(&harness).await;
        let session_before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("the identity's status")
            .session_id;
        let observer = meerkat_mob::MobSessionService::acquire_runtime_adapter(
            harness.concrete.as_ref(),
            None,
        )
        .expect("acquire the operator fixture runtime owner")
        .expect("persistent owner");
        let operation = CompactOperation {
            ctx: harness.identity_ctx(),
            identity: harness.identity.clone(),
            expected_alias: None,
            observer,
            admission: Arc::new(AdmitsOnTheSessionAResetLeft {
                runtime: harness.identity_runtime.clone(),
            }),
            floors: harness.floors.clone(),
            floor: NonZeroU64::new(256).expect("floor"),
            timeout_ms: 30_000,
            response_id: serde_json::json!(1),
            operation_id: meerkat_core::SessionId::new().to_string(),
        };
        let (sender, _early) = tokio::sync::oneshot::channel();

        let response = harness
            .identity_runtime
            .run_tracked_foreground(async move { Ok(operation.run(sender).await) })
            .await
            .expect("the call answers");

        let error = response.error.expect("the call answers a failure");
        let message = error.message.clone();
        let data = error.data.expect("the failure's data");
        assert_eq!(
            (
                data["kind"].as_str(),
                data["stage"].as_str(),
                message.contains("the temporary threshold may still be on the member"),
                harness.floors.get(&harness.identity).map(NonZeroU64::get),
                harness.seat_threshold().await,
                harness
                    .identity_runtime
                    .status(&harness.identity)
                    .await
                    .expect("the identity's status")
                    .session_id
                    == session_before,
            ),
            (
                Some("compact_member_superseded"),
                Some("dispatch"),
                false,
                None,
                None,
                false,
            ),
            "(kind, stage, whether the answer says a threshold may still be on the member, the \
             registry's floor, the seat's threshold, the same session): {message}"
        );
        harness
            .wait_for_runtime_settled("the maintenance turn admitted on the reset's session")
            .await;
        harness.teardown().await;
    }

    /// A maintenance owner captured before a reset is stale: the reset ends
    /// the incarnation it captured (Core's rotation retires it and seats the
    /// next generation on a fresh session), so its delivery is refused before
    /// admission and reaches neither the retired incarnation nor the new one.
    /// A retire would not do: it is Core's release, which keeps the
    /// incarnation, so the same owner's delivery would be admitted.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_stale_pre_admission_owner_cannot_revive_retired_target() {
        let harness = operator_verb_harness("worker:main", "operator-stale-before-admit").await;
        let expected = harness
            .identity_runtime
            .capture_incarnation(&harness.identity)
            .await
            .expect("capture owner");
        let before = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("before");
        harness
            .identity_runtime
            .reset_tracked(&harness.identity)
            .await
            .expect("reset");
        let reset = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("reset");
        assert_ne!(
            reset.session_id, before.session_id,
            "the reset's fresh session"
        );
        let input = crate::identity_first::DispatchInput::system("must never be admitted")
            .with_idempotency("stale-maintenance")
            .with_correlation(meerkat_core::SessionId::new().to_string());
        let result = harness
            .identity_runtime
            .dispatch_with_expected_incarnation(&harness.identity, None, Some(&expected), &input)
            .await;
        assert!(
            matches!(
                &result,
                Err(crate::identity_first::IdentityRuntimeError::PostAdmissionSuperseded { .. })
            ),
            "{:?}",
            result.as_ref().map(|_| "admitted")
        );
        let after = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status");
        // Nothing revived the retired incarnation: the identity is on the one
        // the reset left.
        assert_eq!(after.session_id, reset.session_id);
        assert_eq!(after.agent_runtime_id, reset.agent_runtime_id);
        assert!(harness.floors.get(&harness.identity).is_none());
        harness.teardown().await;
    }

    struct FailingCompletionObserver {
        inner: Arc<meerkat_runtime::MeerkatMachine>,
        failing: AtomicBool,
    }

    struct AdmissionReplyLost {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl CompactAdmission for AdmissionReplyLost {
        async fn dispatch(
            &self,
            runtime: &crate::identity_first::IdentityRuntime,
            identity: &AgentIdentity,
            incarnation: &crate::identity_first::runtime::CapturedIncarnation,
            input: &crate::identity_first::DispatchInput,
        ) -> Result<
            crate::identity_first::runtime::DispatchOutcome,
            crate::identity_first::IdentityRuntimeError,
        > {
            self.calls.fetch_add(1, Ordering::SeqCst);
            IdentityCompactionAdmission
                .dispatch(runtime, identity, incarnation, input)
                .await?;
            Err(
                crate::identity_first::IdentityRuntimeError::ActorAdmissionTimeout {
                    identity: identity.clone(),
                    operation: "test.admission_reply",
                    waited: Duration::from_millis(1),
                    command: None,
                },
            )
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_uncertain_admission_keeps_original_key_and_cleanup_without_resend() {
        use meerkat_runtime::SessionServiceRuntimeExt;
        let harness = held_compaction_harness("operator-admission-uncertain").await;
        let admission = Arc::new(AdmissionReplyLost {
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let observer = meerkat_mob::MobSessionService::acquire_runtime_adapter(
            harness.concrete.as_ref(),
            None,
        )
        .expect("acquire the operator fixture runtime owner")
        .expect("persistent owner");
        let operation_id = meerkat_core::SessionId::new().to_string();
        let key = format!("meta-compact:{operation_id}");
        let operation = CompactOperation {
            ctx: harness.identity_ctx(),
            identity: harness.identity.clone(),
            expected_alias: None,
            observer: observer.clone(),
            admission: admission.clone(),
            floors: harness.floors.clone(),
            floor: NonZeroU64::new(256).expect("floor"),
            timeout_ms: 1,
            response_id: serde_json::json!(1),
            operation_id,
        };
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let runtime = harness.identity_runtime.clone();
        let owner = tokio::spawn(async move {
            runtime
                .run_tracked_foreground(async move { Ok(operation.run(sender).await) })
                .await
        });
        wait_for_held_compaction(&harness).await;
        let response = tokio::time::timeout(Duration::from_secs(15), receiver)
            .await
            .expect("bounded admission response")
            .expect("response");
        let early = response.error.expect("error");
        // The early answer is the only one the caller gets, and it is given
        // while the threshold is on the member: it says so.
        assert!(
            early.message.ends_with(THRESHOLD_MAY_REMAIN),
            "the pending answer ends with the words that the threshold may still be on the \
             member: {}",
            early.message
        );
        assert_eq!(
            early.data.expect("data")["kind"],
            "compact_member_admission_pending"
        );
        assert!(!owner.is_finished());
        assert!(harness.floors.get(&harness.identity).is_some());
        let session = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("status")
            .session_id
            .expect("session");
        let original = observer
            .input_state_by_idempotency_key(&session, &key)
            .await
            .expect("input read")
            .expect("admitted original input")
            .state
            .input_id;
        release_compaction_and_join(&harness).await;
        let response = owner.await.expect("owner").expect("result");
        assert_eq!(
            response.error.expect("timeout error").data.expect("data")["stage"],
            "profile_restored"
        );
        assert_eq!(admission.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            observer
                .input_state_by_idempotency_key(&session, &key)
                .await
                .expect("same-key read")
                .expect("original input retained")
                .state
                .input_id,
            original,
        );
        assert!(harness.floors.get(&harness.identity).is_none());
        harness.run_exact_probe("after lost admission reply").await;
        harness.teardown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_preparation_read_failure_does_not_install_or_strand_floor() {
        let harness = operator_verb_harness("worker:main", "operator-preflight-read").await;
        let other = operator_verb_harness("worker:other", "operator-other-store").await;
        let before = harness
            .identity_runtime
            .capture_incarnation(&harness.identity)
            .await
            .expect("capture");
        let mut ctx = harness.identity_ctx();
        ctx.transcript_edit_service = Some(other.concrete.clone());
        let operation = CompactOperation {
            ctx,
            identity: harness.identity.clone(),
            expected_alias: None,
            observer: meerkat_mob::MobSessionService::acquire_runtime_adapter(
                harness.concrete.as_ref(),
                None,
            )
            .expect("acquire the operator fixture runtime owner")
            .expect("observer"),
            admission: Arc::new(IdentityCompactionAdmission),
            floors: harness.floors.clone(),
            floor: NonZeroU64::new(256).expect("floor"),
            timeout_ms: 1,
            response_id: serde_json::json!(1),
            operation_id: meerkat_core::SessionId::new().to_string(),
        };
        let (sender, _receiver) = tokio::sync::oneshot::channel();
        let response = operation.run(sender).await;
        assert_eq!(
            response.error.expect("read error").data.expect("data")["stage"],
            "before"
        );
        assert!(harness.floors.get(&harness.identity).is_none());
        assert_eq!(
            harness
                .identity_runtime
                .capture_incarnation(&harness.identity)
                .await
                .expect("owner"),
            before,
        );
        harness.teardown().await;
        other.teardown().await;
    }

    #[async_trait::async_trait]
    impl CompactCompletionObserver for FailingCompletionObserver {
        async fn observe(
            &self,
            session_id: &meerkat_core::SessionId,
            key: &str,
            input_id: &mut Option<meerkat_core::lifecycle::InputId>,
        ) -> Result<Option<meerkat_runtime::CompletionOutcome>, meerkat_runtime::RuntimeDriverError>
        {
            if self.failing.load(Ordering::SeqCst) {
                return Err(meerkat_runtime::RuntimeDriverError::Internal(
                    "injected observation outage".to_string(),
                ));
            }
            CompactCompletionObserver::observe(self.inner.as_ref(), session_id, key, input_id).await
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_observation_error_retains_original_input_and_cleanup_owner() {
        let harness = held_compaction_harness("operator-read-error").await;
        let observer = Arc::new(FailingCompletionObserver {
            inner: meerkat_mob::MobSessionService::acquire_runtime_adapter(
                harness.concrete.as_ref(),
                None,
            )
            .expect("acquire the operator fixture runtime owner")
            .expect("persistent owner"),
            failing: AtomicBool::new(true),
        });
        let operation = CompactOperation {
            ctx: harness.identity_ctx(),
            identity: harness.identity.clone(),
            expected_alias: None,
            observer: observer.clone(),
            admission: Arc::new(IdentityCompactionAdmission),
            floors: harness.floors.clone(),
            floor: NonZeroU64::new(256).expect("floor"),
            timeout_ms: 1,
            response_id: serde_json::json!(1),
            operation_id: meerkat_core::SessionId::new().to_string(),
        };
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let runtime = harness.identity_runtime.clone();
        let owner = tokio::spawn(async move {
            runtime
                .run_tracked_foreground(async move { Ok(operation.run(sender).await) })
                .await
        });
        wait_for_held_compaction(&harness).await;
        let response = tokio::time::timeout(Duration::from_secs(15), receiver)
            .await
            .expect("bounded read error response")
            .expect("response");
        let early = response.error.expect("error");
        // The early answer is the only one the caller gets, and it is given
        // while the threshold is on the member: it says so.
        assert!(
            early.message.ends_with(THRESHOLD_MAY_REMAIN),
            "the pending answer ends with the words that the threshold may still be on the \
             member: {}",
            early.message
        );
        assert_eq!(early.data.expect("data")["stage"], "terminal_pending");
        assert!(harness.floors.get(&harness.identity).is_some());
        assert!(
            !owner.is_finished(),
            "read failure cannot end admitted operation custody"
        );
        observer.failing.store(false, Ordering::SeqCst);
        release_compaction_and_join(&harness).await;
        let response = owner.await.expect("owner task").expect("owned result");
        assert_eq!(
            response.error.expect("deadline error").data.expect("data")["stage"],
            "profile_restored"
        );
        assert!(harness.floors.get(&harness.identity).is_none());
        harness.run_exact_probe("after observer outage").await;
        harness.teardown().await;
    }

    /// Honest timeout semantics: when the maintenance-turn wait gives up, the
    /// error must state what actually happened to the turn - the rollback
    /// rebuild's retire quiesces it, or, when the rollback did not land, it
    /// may still be running on the floored build - instead of implying the
    /// timeout stopped anything. The member must also come back usable: the
    /// rollback rebuild restores the original profile threshold.
    ///
    /// Only the invariants that hold on BOTH branches are asserted. Which
    /// branch runs depends on wall-clock progress the test does not control,
    /// and the optional compaction-evidence clause is dropped whenever its
    /// own bounded read cannot answer.
    #[tokio::test(flavor = "multi_thread")]
    async fn compact_member_timeout_names_the_turn_fate_and_restores_the_member() {
        let harness = operator_verb_harness("worker:main", "operator-compact-timeout").await;
        let fat = "seeded transcript ballast ".repeat(160);
        for turn in 0..4 {
            harness.run_turn(format!("turn {turn}: {fat}")).await;
        }

        // A 1ms wait cannot outlast a real bridge respawn + turn: the wait
        // times out while the verb's machinery is still working.
        let response = rpc(
            &harness,
            "meta/compact_member",
            serde_json::json!({
                "identity": harness.member_alias,
                "floor_tokens": 256,
                "timeout_ms": 1,
            }),
        )
        .await;
        let message = response["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("timeout must surface a typed error: {response:#?}"));
        assert!(
            message.contains("did not complete within 1ms"),
            "the error must name the exhausted deadline: {message}"
        );
        assert!(
            message.contains("quiesced by the rollback rebuild")
                || message.contains("may still be running on the floored build")
                || message
                    .contains("exact maintenance input completed after the observation deadline"),
            "the error must state the in-flight turn's actual fate: {message}"
        );
        assert!(
            !message.contains("did not complete: "),
            "the pre-fix message shape (bare wait error, no turn fate) must be gone: {message}"
        );
        assert!(
            harness.floors.get(&harness.identity).is_none(),
            "the floor registry must be disarmed after a timed-out verb"
        );

        // The member must be usable after the rollback: a probe turn appends.
        //
        // Read off the clock the assertion actually reads. `run_turn` returns on
        // the identity's COMPLETION CURSOR; this reads the DURABLE session
        // surface, which lags it. Sampling once at cursor timing cannot tell a
        // write that has not landed from a member that never accepted the turn -
        // both render as no growth, which is how this failed CI at `3 -> 3`.
        // Third instance of this split in this file: the seeded-length read and
        // the sibling forced-compaction probe were both fixed the same way.
        let restored = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("post-timeout identity status");
        assert_eq!(
            restored.state,
            crate::identity_first::IdentityLifecycleState::Active,
            "rollback must leave the member usable: {response:#?}; status={restored:#?}"
        );
        // The baseline is taken after the turn before it, named: the verb's
        // maintenance turn, which completed after the observation deadline
        // and whose rows can still be landing when the verb answers.
        harness.wait_for_durable_maintenance_turn().await;
        let count_before_probe = harness.settled_transcript_count().await;
        harness
            .run_turn("post-timeout probe turn".to_string())
            .await;
        crate::test_wait::poll_until(
            &format!(
                "the rolled-back member accepted a turn and appended to the durable transcript \
                 (still {count_before_probe} messages)"
            ),
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || harness.transcript_facts().await.0 > count_before_probe,
        )
        .await;

        harness.teardown().await;
    }

    /// `meta/bound_member_transcript` on an idle member session whose tool
    /// pair straddles the naive cut point: the commit must succeed with the
    /// pair kept whole, and the resulting transcript must start with the
    /// operator marker followed by the intact pair.
    #[tokio::test(flavor = "multi_thread")]
    async fn bound_member_transcript_commits_a_pair_safe_cut() {
        let harness = operator_verb_harness("worker:main", "operator-bound-verb").await;
        let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
            Arc::clone(&harness.concrete) as _;

        // Commit one ordinary turn so the session is materialized/idle, then
        // seed the tool-pair fixture through the SAME audited edit surface
        // the verb uses (append at the end; the whole-transcript shape
        // validation admits the adjacent pair). The turn just finished, so a
        // still-draining runtime admission can answer Busy briefly; that is
        // the documented posture, retried here rather than raced.
        const SEED_TURN: &str = "seed one committed turn";
        harness.run_turn(SEED_TURN.to_string()).await;
        let session_id = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("identity status")
            .session_id
            .expect("identity session");
        // The seed turn's rows must be durable before any index is derived
        // from the transcript; completion alone does not promise that.
        wait_for_durable_turn(&service, &session_id, SEED_TURN).await;
        // Every index below is derived from this length, so it must be read
        // off a SETTLED transcript. `run_turn` waits on the identity's
        // completion cursor, which advances when the turn completes - not when
        // the turn's rows are durable in the session store, which is the
        // surface both this rewrite and the verb read. Snapshotting on the
        // cursor's timing is a racing read: under full-suite contention two
        // further rows landed between the snapshot and the rewrite and every
        // derived index was wrong (`removed` 7 against an expected 4, 1-of-5
        // full-suite runs). Quiesce on the durable surface instead.
        let seeded_len = settled_transcript_len(&service, &session_id).await;
        let (assistant, results) = tool_use_pair("call-straddle");
        let fixture = vec![
            mixed_completion_entry("job-before-cut"),
            user("older"),
            assistant,
            results,
            user("tail"),
        ];
        let fixture_len = fixture.len();
        // The turn just finished, so a still-draining runtime admission can
        // answer Busy briefly; that is the documented posture, retried here
        // rather than raced. Kept tight deliberately: the refusal is TRUE when
        // it happens, so a longer wait would only delay a correct answer and
        // hide the mechanism behind it.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let request = meerkat_core::service::SessionTranscriptRewriteRequest {
                selection: meerkat_core::TranscriptRewriteSelection::MessageRange {
                    start: seeded_len,
                    end: seeded_len,
                },
                replacement: fixture.clone(),
                reason: meerkat_core::TranscriptRewriteReason::new("test_seed"),
                actor: Some("operator-verb-test".to_string()),
                expected_parent_revision: None,
                running_behavior: meerkat_core::TranscriptEditRunningBehavior::default(),
            };
            match service
                .rewrite_session_transcript(&session_id, request)
                .await
            {
                Ok(_) => break,
                Err(SessionError::Busy { .. }) if std::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(err) => panic!("fixture seed rewrite failed: {err}"),
            }
        }

        // Transcript is now [..seeded_len ordinary rows, mixed completion notice,
        // older, assistant, results, tail] with the results row at index
        // seeded_len + 3. keep_last = 2 naively cuts at len - 2 = seeded_len
        // + 3, which IS the tool_results row; the pair-safe cut walks back
        // one to keep the pair whole (removed = seeded_len + 2, kept = 3),
        // dropping the completion entry with the rest.
        //
        // Pin that premise before spending it on `removed` below. If anything
        // else reached the transcript, this fails naming the race rather than
        // surfacing later as unexplained index arithmetic.
        let staged_len = transcript_len(&service, &session_id).await;
        assert_eq!(
            staged_len,
            seeded_len + fixture_len,
            "the seeded fixture must be the whole of the transcript growth: expected the \
             {seeded_len} settled rows plus the {fixture_len} fixture rows, saw {staged_len}. A \
             different count means rows landed alongside the fixture and every index below is \
             derived from a stale premise."
        );
        let response = rpc(
            &harness,
            "meta/bound_member_transcript",
            serde_json::json!({
                "identity": harness.member_alias,
                "keep_last": 2,
            }),
        )
        .await;
        assert!(
            response["error"].is_null(),
            "bound_member_transcript must succeed on an idle session: {response:#?}"
        );
        let result = &response["result"];
        assert_eq!(result["bounded"], Value::Bool(true), "{result:#?}");
        assert_eq!(
            result["removed"],
            serde_json::json!(seeded_len + 2),
            "the cut must walk back off the tool_results row: {result:#?}"
        );
        assert_eq!(
            result["dropped_completion_entries"],
            serde_json::json!(1),
            "the mixed completion notice must count once when dropped: {result:#?}"
        );
        assert!(result["revision"].as_str().is_some(), "{result:#?}");

        let page = service
            .read_history(
                &session_id,
                meerkat_core::service::SessionHistoryQuery {
                    offset: 0,
                    limit: None,
                },
            )
            .await
            .expect("read bounded transcript");
        assert_eq!(page.messages.len(), 4, "marker + intact pair + tail");
        assert!(
            matches!(page.messages[0], Message::SystemNotice(_)),
            "bounded transcript must lead with the operator marker"
        );
        assert!(
            matches!(page.messages[1], Message::BlockAssistant(_))
                && matches!(page.messages[2], Message::ToolResults { .. }),
            "the straddled tool pair must survive whole"
        );

        harness.teardown().await;
    }

    /// `method` with `params`, sent again while the member's session answers
    /// busy (`-32015`): a turn that just finished can hold its runtime
    /// admission for a moment.
    async fn rpc_when_idle(harness: &OperatorVerbHarness, method: &str, params: Value) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let response = rpc(harness, method, params.clone()).await;
            if response["error"]["code"] == serde_json::json!(OPERATOR_SESSION_BUSY_CODE)
                && std::time::Instant::now() < deadline
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            return response;
        }
    }

    /// `meta/prune_member_system_rows` maps onto Meerkat's
    /// `prune_system_rows`: the ordinary System rows the host names (index
    /// and content digest, from a history read) go in one audited rewrite of
    /// the member's session; a stale reference is refused typed (`-32602`,
    /// `data.kind` `system_row_prune_refused` with the row's index and
    /// cause) and nothing is written; a request that names no row prunes
    /// nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn prune_member_system_rows_maps_to_the_core_door() {
        let harness = operator_verb_harness("worker:main", "operator-prune-verb").await;
        let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
            Arc::clone(&harness.concrete) as _;
        const SEED_TURN: &str = "seed one committed turn";
        harness.run_turn(SEED_TURN.to_string()).await;
        let session_id = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("identity status")
            .session_id
            .expect("identity session");
        wait_for_durable_turn(&service, &session_id, SEED_TURN).await;
        let seeded_len = settled_transcript_len(&service, &session_id).await;
        // Two prompts an earlier boot wrote, after the committed turn.
        let legacy = [
            "Legacy prompt one: you keep the team's schedule.",
            "Legacy prompt two: you keep the team's schedule and travel.",
        ];
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let request = meerkat_core::service::SessionTranscriptRewriteRequest {
                selection: meerkat_core::TranscriptRewriteSelection::MessageRange {
                    start: seeded_len,
                    end: seeded_len,
                },
                replacement: legacy
                    .iter()
                    .map(|content| {
                        Message::System(meerkat_core::types::SystemMessage::new(
                            (*content).to_string(),
                        ))
                    })
                    .collect(),
                reason: meerkat_core::TranscriptRewriteReason::new("test_seed"),
                actor: Some("operator-verb-test".to_string()),
                expected_parent_revision: None,
                running_behavior: meerkat_core::TranscriptEditRunningBehavior::default(),
            };
            match service
                .rewrite_session_transcript(&session_id, request)
                .await
            {
                Ok(_) => break,
                Err(SessionError::Busy { .. }) if std::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(err) => panic!("legacy prompt seed rewrite failed: {err}"),
            }
        }
        let staged_len = transcript_len(&service, &session_id).await;
        assert_eq!(staged_len, seeded_len + 2, "the seed is the whole growth");
        let digest = |content: &str| {
            meerkat_core::InstructionContentDigest::for_body(content)
                .as_str()
                .to_string()
        };

        let stale = rpc_when_idle(
            &harness,
            "meta/prune_member_system_rows",
            serde_json::json!({
                "identity": harness.member_alias,
                "remove": [{"index": seeded_len, "content_sha256": digest("an earlier read")}],
            }),
        )
        .await;
        assert_eq!(
            stale["error"]["code"],
            serde_json::json!(-32602),
            "{stale:#?}"
        );
        assert_eq!(
            stale["error"]["data"],
            serde_json::json!({
                "kind": "system_row_prune_refused",
                "index": seeded_len,
                "cause": "digest_mismatch",
            }),
            "{stale:#?}"
        );
        assert_eq!(
            transcript_len(&service, &session_id).await,
            staged_len,
            "a refused prune writes nothing"
        );

        let response = rpc_when_idle(
            &harness,
            "meta/prune_member_system_rows",
            serde_json::json!({
                "identity": harness.member_alias,
                "remove": [
                    {"index": seeded_len, "content_sha256": digest(legacy[0])},
                    {"index": seeded_len + 1, "content_sha256": digest(legacy[1])},
                ],
                "note": "legacy prompts",
            }),
        )
        .await;
        assert!(response["error"].is_null(), "{response:#?}");
        let result = &response["result"];
        assert_eq!(result["pruned"], Value::Bool(true), "{result:#?}");
        assert_eq!(result["removed_rows"], serde_json::json!(2), "{result:#?}");
        assert_eq!(
            result["retired_bodies"],
            serde_json::json!(0),
            "{result:#?}"
        );
        assert_eq!(
            result["message_count"],
            serde_json::json!(seeded_len),
            "{result:#?}"
        );
        assert!(result["revision"].as_str().is_some(), "{result:#?}");
        let page = service
            .read_history(
                &session_id,
                meerkat_core::service::SessionHistoryQuery {
                    offset: 0,
                    limit: None,
                },
            )
            .await
            .expect("read the pruned transcript");
        assert_eq!(page.messages.len(), seeded_len);
        assert!(
            !page.messages.iter().any(|message| matches!(
                message,
                Message::System(system) if legacy.contains(&system.content.as_str())
            )),
            "the legacy prompts are gone"
        );

        let quiet = rpc_when_idle(
            &harness,
            "meta/prune_member_system_rows",
            serde_json::json!({"identity": harness.member_alias, "remove": []}),
        )
        .await;
        assert!(quiet["error"].is_null(), "{quiet:#?}");
        assert_eq!(quiet["result"]["pruned"], Value::Bool(false), "{quiet:#?}");
        assert_eq!(quiet["result"]["removed_rows"], serde_json::json!(0));

        harness.teardown().await;
    }

    /// A stale `expected_parent_revision` answers typed: `-32602` with data
    /// `{kind: "transcript_revision_conflict", expected, actual}`, nothing
    /// written. The host reads again: a retry on `actual` commits.
    #[tokio::test]
    async fn prune_member_system_rows_answers_a_stale_revision_typed() {
        let harness = operator_verb_harness("worker:main", "operator-prune-stale-revision").await;
        let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
            Arc::clone(&harness.concrete) as _;
        const SEED_TURN: &str = "seed one committed turn";
        const LEGACY: &str = "Legacy prompt: you keep the team's schedule.";
        harness.run_turn(SEED_TURN.to_string()).await;
        let session_id = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("identity status")
            .session_id
            .expect("identity session");
        wait_for_durable_turn(&service, &session_id, SEED_TURN).await;
        let seeded_len = settled_transcript_len(&service, &session_id).await;

        // The revision a host read, then a later write.
        let read = rpc_when_idle(
            &harness,
            "meta/prune_member_system_rows",
            serde_json::json!({"identity": harness.member_alias, "remove": []}),
        )
        .await;
        let read_revision = read["result"]["revision"]
            .as_str()
            .unwrap_or_else(|| panic!("an empty prune answers the revision: {read:#?}"))
            .to_string();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let request = meerkat_core::service::SessionTranscriptRewriteRequest {
                selection: meerkat_core::TranscriptRewriteSelection::MessageRange {
                    start: seeded_len,
                    end: seeded_len,
                },
                replacement: vec![Message::System(meerkat_core::types::SystemMessage::new(
                    LEGACY.to_string(),
                ))],
                reason: meerkat_core::TranscriptRewriteReason::new("test_seed"),
                actor: Some("operator-verb-test".to_string()),
                expected_parent_revision: None,
                running_behavior: meerkat_core::TranscriptEditRunningBehavior::default(),
            };
            match service
                .rewrite_session_transcript(&session_id, request)
                .await
            {
                Ok(_) => break,
                Err(SessionError::Busy { .. }) if std::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(err) => panic!("legacy prompt seed rewrite failed: {err}"),
            }
        }
        let staged_len = transcript_len(&service, &session_id).await;
        let legacy_row = serde_json::json!({
            "index": seeded_len,
            "content_sha256": meerkat_core::InstructionContentDigest::for_body(LEGACY)
                .as_str()
                .to_string(),
        });

        let stale = rpc_when_idle(
            &harness,
            "meta/prune_member_system_rows",
            serde_json::json!({
                "identity": harness.member_alias,
                "remove": [legacy_row.clone()],
                "expected_parent_revision": read_revision,
            }),
        )
        .await;
        assert_eq!(
            stale["error"]["code"],
            serde_json::json!(-32602),
            "{stale:#?}"
        );
        assert_eq!(
            stale["error"]["data"]["kind"],
            serde_json::json!("transcript_revision_conflict"),
            "{stale:#?}"
        );
        assert_eq!(
            stale["error"]["data"]["expected"],
            serde_json::json!(read_revision),
            "{stale:#?}"
        );
        let actual = stale["error"]["data"]["actual"]
            .as_str()
            .unwrap_or_else(|| panic!("the conflict names the current revision: {stale:#?}"))
            .to_string();
        assert_ne!(actual, read_revision, "the transcript moved since the read");
        assert_eq!(
            transcript_len(&service, &session_id).await,
            staged_len,
            "a stale prune writes nothing"
        );

        let retried = rpc_when_idle(
            &harness,
            "meta/prune_member_system_rows",
            serde_json::json!({
                "identity": harness.member_alias,
                "remove": [legacy_row],
                "expected_parent_revision": actual,
            }),
        )
        .await;
        assert!(retried["error"].is_null(), "{retried:#?}");
        assert_eq!(
            retried["result"]["parent_revision"],
            serde_json::json!(actual),
            "{retried:#?}"
        );
        assert_eq!(
            retried["result"]["removed_rows"],
            serde_json::json!(1),
            "{retried:#?}"
        );

        harness.teardown().await;
    }

    /// A session Core holds (a durable tail held for recovery, a refused
    /// recovery, quarantined evidence, an audited-endpoint divergence)
    /// answers with the kinds and code Meta answers a held wake with:
    /// `mob_member_session_resume_held`, or
    /// `mob_member_session_repair_required` with its operator path, both
    /// carrying the `durable_resume_hold`.
    #[test]
    fn a_prune_on_a_held_session_answers_the_wake_held_kinds() {
        let identity = AgentIdentity::parse("worker:main").expect("identity");
        let session_id = meerkat_core::SessionId::new();
        for hold in [
            meerkat_core::service::DurableResumeHold::TailHeldForRecovery,
            meerkat_core::service::DurableResumeHold::RecoveryRefused,
            meerkat_core::service::DurableResumeHold::EvidenceQuarantined,
            meerkat_core::service::DurableResumeHold::AuditedEndpointDivergence,
        ] {
            let response = prune_member_system_rows_error(
                serde_json::json!(1),
                &identity,
                &session_id,
                hold.session_error(session_id.clone()),
            );
            let expected = crate::rpc::identity_json_rpc_error(
                &crate::identity_first::IdentityRuntimeError::WakeHeld {
                    identity: identity.clone(),
                    session_id: session_id.clone(),
                    hold: crate::identity_first::WakeHold::DurableResume(hold),
                    detail: String::new(),
                },
            );
            let error = response
                .error
                .unwrap_or_else(|| panic!("{hold}: an error answer"));
            assert_eq!(error.code, expected.code, "{hold}");
            assert_eq!(
                error.data, expected.data,
                "{hold}: the held-wake kind and data, reused"
            );
        }
    }

    /// Every other failure is the catch-all `-32000`, its message naming
    /// it: an archived or missing session, a malformed document.
    #[test]
    fn other_prune_failures_answer_the_catch_all() {
        let identity = AgentIdentity::parse("worker:main").expect("identity");
        let session_id = meerkat_core::SessionId::new();
        for err in [
            SessionError::NotFound {
                id: session_id.clone(),
            },
            SessionError::Agent(meerkat_core::error::AgentError::ConfigError(
                "transcript history state is malformed: the activation rows are torn".to_string(),
            )),
        ] {
            let message = err.to_string();
            let response =
                prune_member_system_rows_error(serde_json::json!(1), &identity, &session_id, err);
            let error = response.error.expect("an error answer");
            assert_eq!(error.code, -32000, "{message}");
            assert!(error.message.contains(&message), "{}", error.message);
            assert!(error.data.is_none(), "{message}");
        }
    }

    fn instruction_activation(
        revision_id: &str,
        activation_id: &str,
        expectation: Value,
        supersedes: Option<&str>,
        body: &str,
    ) -> Value {
        let mut activation = serde_json::json!({
            "revision": {
                "namespace": "host",
                "key": "persona",
                "revision_id": revision_id,
                "content_sha256": meerkat_core::InstructionContentDigest::for_body(body).as_str(),
            },
            "activation_id": activation_id,
            "expectation": expectation,
            "body": body,
        });
        if let Some(supersedes) = supersedes {
            activation["supersedes"] = serde_json::json!(supersedes);
        }
        activation
    }

    async fn whole_history(
        service: &Arc<dyn crate::memory::hygienist::TranscriptEditSessionService>,
        session_id: &meerkat_core::types::SessionId,
    ) -> Vec<Value> {
        service
            .read_history(
                session_id,
                meerkat_core::service::SessionHistoryQuery {
                    offset: 0,
                    limit: None,
                },
            )
            .await
            .expect("read history")
            .messages
            .iter()
            .map(|message| serde_json::to_value(message).expect("message json"))
            .collect()
    }

    /// The two operator verbs that check an activation or a wired transcript
    /// service before they resolve their target refuse a generated id that
    /// is not the member's registered binding with the typed stale-binding
    /// refusal, through the operator response path, as the stdio identity
    /// methods do.
    #[tokio::test(flavor = "multi_thread")]
    async fn operator_verbs_with_preconditions_refuse_a_stale_runtime_id() {
        let harness = operator_verb_harness("worker:main", "operator-stale-runtime-id").await;
        let registered = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("identity status");
        assert_eq!(
            registered
                .agent_runtime_id
                .as_ref()
                .map(crate::identity_first::AgentRuntimeId::as_str),
            Some("rt:worker:main:0"),
            "the harness binds generation 0"
        );
        let expected = serde_json::json!({
            "code": -32000,
            "message": "identity runtime binding for worker:main points at \
                        rt:worker:main:0, but requested live member is rt:worker:main:1",
            "data": {
                "kind": "stale_identity_runtime_binding",
                "identity": "worker:main",
                "registered_runtime_member_id": "rt:worker:main:0",
                "live_runtime_member_id": "rt:worker:main:1",
                "registered_session_id": registered
                    .session_id
                    .as_ref()
                    .map(ToString::to_string),
                "live_session_id": null,
            },
        });
        for (method, params) in [
            (
                "meta/member_activate_instruction",
                serde_json::json!({
                    "identity": "rt:worker:main:1",
                    "activation": instruction_activation(
                        "r1",
                        "a1",
                        serde_json::json!({"kind": "absent"}),
                        None,
                        "Use the tools you were granted.",
                    ),
                }),
            ),
            (
                "meta/bound_member_transcript",
                serde_json::json!({"identity": "rt:worker:main:1"}),
            ),
            (
                "meta/prune_member_system_rows",
                serde_json::json!({"identity": "rt:worker:main:1", "remove": []}),
            ),
        ] {
            let response = rpc(&harness, method, params).await;
            assert_eq!(response["error"], expected, "{method}: {response:#?}");
        }
        harness.teardown().await;
    }

    /// `meta/member_activate_instruction` appends forward: the transcript
    /// before the activation is unchanged and one activation row follows it.
    /// Re-applying the effective activation is a typed `duplicate` with no
    /// second row, and the read verb returns the one durable record.
    #[tokio::test(flavor = "multi_thread")]
    async fn member_activate_instruction_appends_forward_and_reapply_is_duplicate() {
        let harness = operator_verb_harness("worker:main", "operator-instruction-verb").await;
        let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
            Arc::clone(&harness.concrete) as _;
        const SEED_TURN: &str = "seed one committed turn";
        harness.run_turn(SEED_TURN.to_string()).await;
        let session_id = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("identity status")
            .session_id
            .expect("identity session");
        wait_for_durable_turn(&service, &session_id, SEED_TURN).await;
        let before = whole_history(&service, &session_id).await;

        const BODY: &str = "Use the tools you were granted; your skills changed.";
        let activation = instruction_activation(
            "r1",
            "a1",
            serde_json::json!({"kind": "absent"}),
            None,
            BODY,
        );
        let params = serde_json::json!({
            "identity": harness.member_alias,
            "activation": activation,
        });
        let response = rpc(&harness, "meta/member_activate_instruction", params.clone()).await;
        assert!(response["error"].is_null(), "{response:#?}");
        assert_eq!(
            response["result"]["receipt"]["disposition"],
            serde_json::json!("applied"),
            "{response:#?}"
        );

        let after = whole_history(&service, &session_id).await;
        assert_eq!(after.len(), before.len() + 1, "exactly one row is appended");
        assert_eq!(
            after[..before.len()],
            before[..],
            "the transcript before the activation is not rewritten"
        );
        assert!(
            after[before.len()].to_string().contains(BODY),
            "the appended row carries the instruction: {}",
            after[before.len()]
        );

        let again = rpc(&harness, "meta/member_activate_instruction", params).await;
        assert!(again["error"].is_null(), "{again:#?}");
        assert_eq!(
            again["result"]["receipt"]["disposition"],
            serde_json::json!("duplicate"),
            "{again:#?}"
        );
        assert_eq!(
            whole_history(&service, &session_id).await.len(),
            after.len(),
            "a duplicate appends nothing"
        );

        // The owner's own refusals stay typed and append nothing: a body that
        // does not match its declared digest, and a stale expectation (the
        // host believed no activation was effective).
        let mut mismatched = instruction_activation(
            "r2",
            "a2",
            serde_json::json!({"kind": "effective", "activation_id": "a1"}),
            Some("a1"),
            "the second body",
        );
        mismatched["body"] = serde_json::json!("a different body");
        let stale = instruction_activation(
            "r2",
            "a2",
            serde_json::json!({"kind": "absent"}),
            None,
            "the second body",
        );
        for (activation, refusal) in [
            (mismatched, "digest_mismatch"),
            (stale, "effective_activation_conflict"),
        ] {
            let refused = rpc(
                &harness,
                "meta/member_activate_instruction",
                serde_json::json!({"identity": harness.member_alias, "activation": activation}),
            )
            .await;
            assert_eq!(
                refused["error"]["code"],
                serde_json::json!(-32602),
                "{refused:#?}"
            );
            assert_eq!(
                refused["error"]["data"]["class"],
                serde_json::json!("session"),
                "{refused:#?}"
            );
            assert_eq!(
                refused["error"]["data"]["instruction_activation_error_code"],
                serde_json::json!(refusal),
                "{refused:#?}"
            );
        }
        assert_eq!(
            whole_history(&service, &session_id).await.len(),
            after.len(),
            "a refused activation appends nothing"
        );

        let page = rpc(
            &harness,
            "meta/member_instruction_activations",
            serde_json::json!({
                "identity": harness.member_alias,
                "namespace": "host",
                "key": "persona",
            }),
        )
        .await;
        assert!(page["error"].is_null(), "{page:#?}");
        let records = page["result"]["page"]["records"]
            .as_array()
            .expect("records array");
        assert_eq!(records.len(), 1, "{page:#?}");
        assert_eq!(
            records[0]["identity"]["activation_id"],
            serde_json::json!("a1"),
            "{page:#?}"
        );

        harness.teardown().await;
    }

    /// Seed one committed turn, activate one keyed host instruction on the
    /// member through `meta/member_activate_instruction`, and return the
    /// member's roster identity, the source a mob fork names.
    async fn seed_activated_source(
        harness: &OperatorVerbHarness,
        member: &str,
    ) -> meerkat_mob::ids::AgentIdentity {
        let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
            Arc::clone(&harness.concrete) as _;
        const SEED_TURN: &str = "seed one committed turn";
        harness.run_turn(SEED_TURN.to_string()).await;
        let session_id = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("identity status")
            .session_id
            .expect("identity session");
        wait_for_durable_turn(&service, &session_id, SEED_TURN).await;
        let activation = instruction_activation(
            "r1",
            "a1",
            serde_json::json!({"kind": "absent"}),
            None,
            "Answer in French.",
        );
        let response = rpc(
            harness,
            "meta/member_activate_instruction",
            serde_json::json!({ "identity": harness.member_alias, "activation": activation }),
        )
        .await;
        assert!(response["error"].is_null(), "{response:#?}");
        meerkat_mob::ids::AgentIdentity::from(
            crate::member_comms_id::mob_member_id_str(member).into_owned(),
        )
    }

    /// The call `fork_off` makes: a fork that starts its own first turn. Like
    /// Meerkat's `fork_off`, it forks a turn-driven child whatever the role
    /// profile's runtime mode is, since the bounded first turn tracks its
    /// completion.
    async fn self_starting_fork(
        harness: &OperatorVerbHarness,
        source: &meerkat_mob::ids::AgentIdentity,
    ) -> Result<meerkat_mob::ForkMemberBoundedRunOutcome, meerkat_mob::BoundedMemberRunError> {
        harness
            .runtime
            .mob_handle()
            .fork_member_then_run_bounded(
                source,
                meerkat_mob::SpawnMemberSpec::new(
                    meerkat_mob::ProfileName::from("worker"),
                    meerkat_mob::ids::AgentIdentity::from("fork-a"),
                )
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
                .with_initial_message("Summarize the conversation so far."),
                None,
                "summary",
                4096,
                meerkat_core::DurableForkSourceAdmission::Quiescent,
            )
            .await
    }

    fn assert_policy_refusal(
        outcome: Result<
            meerkat_mob::ForkMemberBoundedRunOutcome,
            meerkat_mob::BoundedMemberRunError,
        >,
    ) {
        match outcome {
            Err(meerkat_mob::BoundedMemberRunError::Admission(
                meerkat_mob::MobError::ForkInstructionRefused { refusal, .. },
            )) => assert_eq!(
                refusal.cause,
                meerkat_core::ForkInstructionRefusalCause::PolicyRefuses,
                "{refusal:?}"
            ),
            other => panic!("expected the typed fork instruction refusal, got {other:?}"),
        }
    }

    async fn assert_no_fork_member(harness: &OperatorVerbHarness) {
        assert!(
            harness
                .runtime
                .mob_handle()
                .list_members()
                .await
                .iter()
                .all(|entry| entry.agent_identity.as_str() != "fork-a"),
            "a refused fork commits nothing"
        );
    }

    /// Meerkat's default: a self-starting fork of a member with an activated
    /// host instruction is refused, typed, before anything is committed.
    #[tokio::test(flavor = "multi_thread")]
    async fn fork_off_of_an_activated_member_is_refused_typed_by_default() {
        let harness = operator_verb_harness_with_fork_policy(
            "worker:main",
            "fork-policy-default",
            meerkat_core::ForkInstructionPolicy::RequireExplicitActivation,
        )
        .await;
        let source = seed_activated_source(&harness, "worker:main").await;
        assert_policy_refusal(self_starting_fork(&harness, &source).await);
        assert_no_fork_member(&harness).await;
        harness.teardown().await;
    }

    /// The host opted in: the fork re-activates the inherited key in the
    /// child, and the child's first turn runs.
    #[tokio::test(flavor = "multi_thread")]
    async fn fork_off_of_an_activated_member_runs_when_the_host_opts_in() {
        let harness = operator_verb_harness_with_fork_policy(
            "worker:main",
            "fork-policy-reactivate",
            meerkat_core::ForkInstructionPolicy::ReactivateInherited,
        )
        .await;
        let source = seed_activated_source(&harness, "worker:main").await;
        let outcome = self_starting_fork(&harness, &source).await;
        assert!(outcome.is_ok(), "the re-activated child runs: {outcome:?}");
        harness.teardown().await;
    }

    /// `refuse`: every fork that would inherit an activation is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn fork_off_of_an_activated_member_is_refused_under_refuse() {
        let harness = operator_verb_harness_with_fork_policy(
            "worker:main",
            "fork-policy-refuse",
            meerkat_core::ForkInstructionPolicy::Refuse,
        )
        .await;
        let source = seed_activated_source(&harness, "worker:main").await;
        assert_policy_refusal(self_starting_fork(&harness, &source).await);
        assert_no_fork_member(&harness).await;
        harness.teardown().await;
    }

    /// Meerkat's default leaves a host-driven fork to the host: the console
    /// fork commits the child, and the host activates it before its first
    /// turn (the child's first turn alone is refused until it does).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_console_fork_of_an_activated_member_commits_under_the_default() {
        let harness = operator_verb_harness_with_fork_policy(
            "worker:main",
            "fork-policy-console",
            meerkat_core::ForkInstructionPolicy::RequireExplicitActivation,
        )
        .await;
        seed_activated_source(&harness, "worker:main").await;
        let fork = harness
            .runtime
            .fork_member(
                &harness.member_alias,
                meerkat_mob::SpawnMemberSpec::new(
                    meerkat_mob::ProfileName::from("worker"),
                    meerkat_mob::ids::AgentIdentity::from("fork-b"),
                ),
                None,
            )
            .await;
        assert!(
            fork.is_ok(),
            "a host-driven fork commits under the default: {fork:?}"
        );
        harness.teardown().await;
    }

    /// Mid-turn the activation never interleaves with the running turn:
    /// Meerkat's member door waits at the turn-finalization boundary and
    /// applies there, so the activation lands after the held turn's reply.
    /// Nothing in Meta waits, polls or retries; a refusal at that boundary
    /// (work still queued) is the typed `session_busy` admission class
    /// asserted in the mapping test below.
    #[tokio::test(flavor = "multi_thread")]
    async fn member_activate_instruction_mid_turn_applies_at_the_turn_boundary() {
        let harness =
            Arc::new(operator_verb_harness("worker:main", "operator-instruction-busy").await);
        let service: Arc<dyn crate::memory::hygienist::TranscriptEditSessionService> =
            Arc::clone(&harness.concrete) as _;
        harness
            .run_turn("seed one committed turn".to_string())
            .await;
        harness.gate_armed.store(true, Ordering::SeqCst);
        const HELD_TURN: &str = "held turn";
        let admission = harness
            .identity_runtime
            .send_admission_tracked(
                &harness.identity,
                None,
                &meerkat_core::ContentInput::Text(HELD_TURN.to_string()),
                meerkat_core::types::HandlingMode::Queue,
                None,
            )
            .await
            .expect("held turn admitted");
        // Typed: the gated LLM client fires `entered` once the turn is parked
        // inside the model call. The timeout is only a hang guard.
        tokio::time::timeout(Duration::from_mins(1), harness.entered.notified())
            .await
            .expect("the held turn never reached the LLM call");

        let caller = Arc::clone(&harness);
        let activation = tokio::spawn(async move {
            rpc(
                &caller,
                "meta/member_activate_instruction",
                serde_json::json!({
                    "identity": caller.member_alias,
                    "activation": instruction_activation(
                        "r1",
                        "a1",
                        serde_json::json!({"kind": "absent"}),
                        None,
                        "issued while a turn runs",
                    ),
                }),
            )
            .await
        });
        harness.gate_armed.store(false, Ordering::SeqCst);
        harness.release.notify_waiters();
        let response = tokio::time::timeout(Duration::from_mins(1), activation)
            .await
            .expect("the activation never returned")
            .expect("activation task");
        harness
            .identity_runtime
            .wait_for_completion(
                &harness.identity,
                admission.completion_baseline,
                Duration::from_mins(1),
            )
            .await
            .expect("held turn completes after release");
        assert!(response["error"].is_null(), "{response:#?}");
        assert_eq!(
            response["result"]["receipt"]["disposition"],
            serde_json::json!("applied"),
            "{response:#?}"
        );
        let session_id = harness
            .identity_runtime
            .status(&harness.identity)
            .await
            .expect("identity status")
            .session_id
            .expect("identity session");
        let history = whole_history(&service, &session_id).await;
        let held_input = history
            .iter()
            .position(|message| message.to_string().contains(HELD_TURN))
            .expect("the held turn's input is in the transcript");
        let activation_index =
            response["result"]["receipt"]["record"]["projection_witness"]["message_index"]
                .as_u64()
                .and_then(|index| usize::try_from(index).ok())
                .expect("projection witness message index");
        assert!(
            activation_index > held_input + 1,
            "the activation must land after the held turn's reply, not inside it: \
             activation at {activation_index}, held input at {held_input}: {history:#?}"
        );
        harness.teardown().await;
    }

    /// Every activation failure class keeps its own typed shape: admission
    /// codes, session refusals (with the owner's typed activation code),
    /// runtime authority and owner-task failures never collapse into one.
    #[test]
    fn member_instruction_errors_map_per_class() {
        use meerkat_core::InstructionActivationAdmissionErrorCode as Code;
        use meerkat_mob::MemberInstructionActivationError as Error;
        let map = |error: Error| {
            let response = member_instruction_error_response(serde_json::json!(1), error);
            let error = response.error.expect("an error response");
            (error.code, error.data.expect("typed data"))
        };
        for (code, rpc_code, wire) in [
            (
                Code::TargetNotMaterialized,
                MEMBER_INSTRUCTION_REFUSED_CODE,
                "target_not_materialized",
            ),
            (
                Code::SessionBusy,
                MEMBER_INSTRUCTION_REFUSED_CODE,
                "session_busy",
            ),
            (
                Code::LiveChannelOpen,
                MEMBER_INSTRUCTION_REFUSED_CODE,
                "live_channel_open",
            ),
            (
                Code::ExternalWriteFenceConflict,
                MEMBER_INSTRUCTION_REFUSED_CODE,
                "external_write_fence_conflict",
            ),
            (
                Code::ExternalWriteFenceBackoff,
                MEMBER_INSTRUCTION_REFUSED_CODE,
                "external_write_fence_backoff",
            ),
            (
                Code::UnsupportedCurrentLowering,
                -32602,
                "unsupported_current_lowering",
            ),
            (
                Code::DurabilityUnavailable,
                -32603,
                "durability_unavailable",
            ),
        ] {
            assert_eq!(
                map(Error::Admission {
                    code,
                    message: "refused".to_string(),
                }),
                (
                    rpc_code,
                    serde_json::json!({"class": "admission", "instruction_activation_code": wire}),
                ),
                "{code:?}"
            );
        }
        let session_id = meerkat_core::types::SessionId::new();
        assert_eq!(
            map(Error::Session(SessionError::Busy { id: session_id })),
            (
                MEMBER_INSTRUCTION_REFUSED_CODE,
                serde_json::json!({"class": "session", "session_error_code": "SESSION_BUSY"}),
            )
        );
        let refused = |code: meerkat_core::InstructionActivationErrorCode| {
            Error::Session(SessionError::FailedWithData {
                message: "refused".to_string(),
                data: serde_json::json!({"instruction_activation_code": code}),
            })
        };
        let (rpc_code, data) = map(refused(
            meerkat_core::InstructionActivationErrorCode::DigestMismatch,
        ));
        assert_eq!(rpc_code, -32602);
        assert_eq!(data["class"], serde_json::json!("session"));
        assert_eq!(
            data["instruction_activation_error_code"],
            serde_json::json!("digest_mismatch")
        );
        let (rpc_code, data) = map(refused(
            meerkat_core::InstructionActivationErrorCode::MalformedActivationHistory,
        ));
        assert_eq!(rpc_code, -32603);
        assert_eq!(
            data["instruction_activation_error_code"],
            serde_json::json!("malformed_activation_history")
        );
        assert_eq!(
            map(Error::Runtime(
                meerkat_runtime::RuntimeDriverError::Destroyed
            )),
            (-32603, serde_json::json!({"class": "runtime"}))
        );
        assert_eq!(
            map(Error::OwnerTask("owner task panicked".to_string())),
            (-32603, serde_json::json!({"class": "owner_task"}))
        );
    }

    /// An identity with no member session is refused typed: Meerkat's
    /// `target_not_materialized` admission class, with nothing appended.
    #[tokio::test(flavor = "multi_thread")]
    async fn member_activate_instruction_refuses_unknown_identities_typed() {
        let harness = operator_verb_harness("worker:main", "operator-instruction-unknown").await;
        let response = rpc(
            &harness,
            "meta/member_activate_instruction",
            serde_json::json!({
                "identity": "worker:nobody",
                "activation": instruction_activation(
                    "r1",
                    "a1",
                    serde_json::json!({"kind": "absent"}),
                    None,
                    "body",
                ),
            }),
        )
        .await;
        assert_eq!(
            response["error"]["code"],
            serde_json::json!(MEMBER_INSTRUCTION_REFUSED_CODE),
            "{response:#?}"
        );
        assert_eq!(
            response["error"]["data"],
            serde_json::json!({
                "class": "admission",
                "instruction_activation_code": "target_not_materialized",
            }),
            "{response:#?}"
        );
        harness.teardown().await;
    }

    /// `meta/bound_member_transcript` while the member is mid-turn: the
    /// service's `SessionError::Busy` surfaces as the verb's typed refusal.
    #[tokio::test(flavor = "multi_thread")]
    async fn bound_member_transcript_refuses_running_sessions_typed() {
        let harness = operator_verb_harness("worker:main", "operator-bound-busy").await;

        // Commit one ordinary turn first so the transcript has messages past
        // keep_last = 1 (a zero-length transcript would no-op before ever
        // reaching the rewrite's Busy check).
        harness
            .run_turn("seed one committed turn".to_string())
            .await;

        // Arm the gate, then hold one member turn in flight inside the LLM
        // call so the session's active runtime admission is observably held.
        harness.gate_armed.store(true, Ordering::SeqCst);
        let admission = harness
            .identity_runtime
            .send_admission_tracked(
                &harness.identity,
                None,
                &meerkat_core::ContentInput::Text("held turn".to_string()),
                meerkat_core::types::HandlingMode::Queue,
                None,
            )
            .await
            .expect("held turn admitted");
        // Backstop only: the admitted turn either reaches the gated LLM call or
        // it never will. Generous so full-suite CPU starvation cannot reach it.
        let deadline = std::time::Instant::now() + Duration::from_mins(1);
        while !harness.in_call.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "the held turn never reached the LLM call: the gate was armed and the turn was \
                 admitted, but `in_call` was never set"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let response = rpc(
            &harness,
            "meta/bound_member_transcript",
            serde_json::json!({
                "identity": harness.member_alias,
                "keep_last": 1,
            }),
        )
        .await;
        assert_eq!(
            response["error"]["code"],
            serde_json::json!(OPERATOR_SESSION_BUSY_CODE),
            "a running session must surface the typed Busy refusal: {response:#?}"
        );
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("quiesce")),
            "the refusal must document quiesce-first: {response:#?}"
        );

        // Release the held turn so shutdown is clean.
        harness.gate_armed.store(false, Ordering::SeqCst);
        harness.release.notify_waiters();
        harness
            .identity_runtime
            .wait_for_completion(
                &harness.identity,
                admission.completion_baseline,
                Duration::from_secs(30),
            )
            .await
            .expect("held turn completed after release");

        harness.teardown().await;
    }

    #[test]
    fn optional_u64_param_rejects_zero_and_non_integers() {
        let params = serde_json::json!({ "floor_tokens": 0 });
        assert!(optional_u64_param(&params, "floor_tokens").is_err());
        let params = serde_json::json!({ "floor_tokens": "many" });
        assert!(optional_u64_param(&params, "floor_tokens").is_err());
        let params = serde_json::json!({});
        assert_eq!(optional_u64_param(&params, "floor_tokens").unwrap(), None);
        let params = serde_json::json!({ "floor_tokens": 2048 });
        assert_eq!(
            optional_u64_param(&params, "floor_tokens").unwrap(),
            Some(2048)
        );
    }

    /// An operator-instruction target refuses a field its kind does not
    /// have, the mob kind's too: an identity or a profile sent with the mob
    /// kind must not widen a write to every member of the gateway's mob.
    #[test]
    fn an_instruction_target_refuses_a_field_its_kind_does_not_have() {
        for target in [
            serde_json::json!({ "kind": "mob", "identity": "triage:main" }),
            serde_json::json!({ "kind": "mob", "profile": "worker" }),
            serde_json::json!({ "kind": "profile", "profile": "worker", "identity": "triage:main" }),
            serde_json::json!({ "kind": "member", "identity": "triage:main", "profile": "worker" }),
        ] {
            assert!(
                serde_json::from_value::<InstructionTargetParams>(target.clone()).is_err(),
                "a target with a field its kind does not have is refused: {target}"
            );
        }
        assert!(
            matches!(
                serde_json::from_value::<InstructionTargetParams>(
                    serde_json::json!({ "kind": "mob" })
                ),
                Ok(InstructionTargetParams::Mob { .. })
            ),
            "the mob target is its kind alone"
        );
    }
}
