#![allow(unused_imports)]

use crate::{
    McpToolError, MobMcpState, decode_public_mob_definition, workgraph_execution_binding_view,
};
use meerkat_contracts::{
    MobCreateParams, MobLifecycleParams, MobLifecycleResult, MobMemberSendParams, MobProfileInput,
    WireAuthBindingRef, WireContentInput, WireMemberRef, WireMobBackendKind, WireMobKickoffNotices,
    WireMobRuntimeMode, WireRuntimeBinding, WireTrustedPeerIdentity,
};
use schemars::{JsonSchema, schema_for};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::convert::TryFrom;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(not(target_arch = "wasm32"))]
use tokio::net::TcpStream;

fn spawn_result_payload(
    mob_id: &meerkat_mob::MobId,
    result: &meerkat_mob::SpawnResult,
) -> meerkat_contracts::MobSpawnResult {
    let identity = result.agent_identity.to_string();
    meerkat_contracts::MobSpawnResult {
        mob_id: mob_id.to_string(),
        agent_identity: identity.clone(),
        member_ref: meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity),
    }
}

fn respawn_receipt_payload(
    mob_id: &meerkat_mob::MobId,
    receipt: &meerkat_mob::MemberRespawnReceipt,
) -> meerkat_contracts::MobRespawnReceipt {
    let identity = receipt.identity.to_string();
    meerkat_contracts::MobRespawnReceipt {
        identity: identity.clone(),
        member_ref: meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity),
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobIdInput {
    mob_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobSpawnInput {
    mob_id: String,
    profile: String,
    agent_identity: String,
    #[serde(default)]
    initial_message: Option<WireContentInput>,
    #[serde(default)]
    runtime_mode: Option<WireMobRuntimeMode>,
    #[serde(default)]
    backend: Option<WireMobBackendKind>,
    #[serde(default)]
    binding: Option<WireRuntimeBinding>,
    #[serde(default)]
    labels: Option<BTreeMap<String, String>>,
    #[serde(default)]
    context: Option<Value>,
    #[serde(default)]
    additional_instructions: Option<Vec<String>>,
    #[serde(default)]
    auth_binding: Option<WireAuthBindingRef>,
    /// Host placement (comms peer id of a bound member host, multi-host
    /// mobs ADJ-7); admission stays with the spawn-exec ladder.
    #[serde(default)]
    placement: Option<String>,
    /// Whether the phases of the member's kickoff are told to its wired
    /// peers: `wired_peers` (the default when omitted) or `off`. With `off`
    /// the first message is still recorded and run once; no peer is sent a
    /// kickoff notice.
    #[serde(default)]
    kickoff_notices: Option<WireMobKickoffNotices>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobSpawnManyInput {
    mob_id: String,
    specs: Vec<MeerkatMobSpawnInputSpec>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobSpawnInputSpec {
    profile: String,
    agent_identity: String,
    #[serde(default)]
    initial_message: Option<WireContentInput>,
    #[serde(default)]
    runtime_mode: Option<WireMobRuntimeMode>,
    #[serde(default)]
    backend: Option<WireMobBackendKind>,
    #[serde(default)]
    binding: Option<WireRuntimeBinding>,
    #[serde(default)]
    labels: Option<BTreeMap<String, String>>,
    #[serde(default)]
    context: Option<Value>,
    #[serde(default)]
    additional_instructions: Option<Vec<String>>,
    #[serde(default)]
    auth_binding: Option<WireAuthBindingRef>,
    /// Host placement (comms peer id of a bound member host, multi-host
    /// mobs ADJ-7); admission stays with the spawn-exec ladder.
    #[serde(default)]
    placement: Option<String>,
    /// Whether the phases of the member's kickoff are told to its wired
    /// peers: `wired_peers` (the default when omitted) or `off`. With `off`
    /// the first message is still recorded and run once; no peer is sent a
    /// kickoff notice.
    #[serde(default)]
    kickoff_notices: Option<WireMobKickoffNotices>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobMemberInput {
    mob_id: String,
    agent_identity: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobReleaseMemberInput {
    mob_id: String,
    agent_identity: String,
    /// The session the caller expects the member to be on. With it the
    /// member is released only while it is on that session; when the seat's
    /// occupant is on another session, or the seat is empty, the call
    /// releases nobody and does nothing else (`release` is `stale`). A
    /// member that holds the seat with no session is refused.
    #[serde(default)]
    expected_session_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobRespawnInput {
    mob_id: String,
    agent_identity: String,
    #[serde(default)]
    initial_message: Option<WireContentInput>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobWireInput {
    mob_id: String,
    member: String,
    peer: MeerkatMobWirePeerTarget,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobWireMembersBatchInput {
    mob_id: String,
    edges: Vec<MeerkatMobWireMembersBatchEdgeInput>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobWireMembersBatchEdgeInput {
    a: String,
    b: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobUnwireInput {
    mob_id: String,
    member: String,
    peer: MeerkatMobUnwirePeerTarget,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MeerkatMobWirePeerTarget {
    Local(String),
    ExternalBinding(MeerkatExternalPeerBindingInput),
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MeerkatMobUnwirePeerTarget {
    Local(String),
    External(MeerkatExternalPeerHandleInput),
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatExternalPeerBindingInput {
    name: String,
    address: String,
    identity: WireTrustedPeerIdentity,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatExternalPeerHandleInput {
    name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobAppendSystemContextInput {
    mob_id: String,
    agent_identity: String,
    text: String,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobEventsInput {
    mob_id: String,
    #[serde(default)]
    after_cursor: u64,
    #[serde(default = "default_limit")]
    limit: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobFlowRunInput {
    mob_id: String,
    flow_id: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatWorkGraphFlowLaunchInput {
    work_item_id: String,
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
    expected_item_revision: u64,
    mob_id: String,
    flow_id: String,
    #[serde(default)]
    params: Value,
    idempotency_key: String,
    #[serde(default)]
    supersedes: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatWorkGraphFlowReconcileInput {
    binding_id: String,
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatWorkGraphFlowBindingGetInput {
    binding_id: String,
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatWorkGraphFlowBindingListInput {
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
    #[serde(default)]
    work_item_id: Option<String>,
    #[serde(default)]
    current_only: bool,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatWorkGraphFlowAbandonUncertainInput {
    binding_id: String,
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
    expected_binding_revision: u64,
    detail: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobRunInput {
    mob_id: String,
    #[serde(default)]
    flow_id: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobRunIdInput {
    mob_id: String,
    run_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobWaitKickoffInput {
    mob_id: String,
    #[serde(default)]
    member_ids: Option<Vec<String>>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobWaitReadyInput {
    mob_id: String,
    #[serde(default)]
    member_ids: Option<Vec<String>>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobProfileCreateInput {
    /// Unique profile name.
    name: String,
    /// Profile definition: the public profile input (model, skills, tools,
    /// etc.) and `auth_binding`. Any other field is an argument error.
    #[schemars(with = "MeerkatMobProfileToolProfile")]
    profile: Value,
}

/// The `profile` argument of the realm profile tools as they advertise it:
/// the public profile input, and the one key these tools take beside it.
#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
#[allow(dead_code)]
struct MeerkatMobProfileToolProfile {
    #[schemars(flatten)]
    public: MobProfileInput,
    /// The realm auth binding the profile's members resolve their
    /// credentials through. A profile read back does not show it.
    #[schemars(default)]
    auth_binding: Option<WireAuthBindingRef>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobProfileNameInput {
    /// Profile name to retrieve.
    name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobProfileUpdateInput {
    /// Profile name to update.
    name: String,
    /// Updated profile definition: the public profile input and
    /// `auth_binding`. It replaces the stored profile whole. Any other field
    /// is an argument error.
    #[schemars(with = "MeerkatMobProfileToolProfile")]
    profile: Value,
    /// Expected current revision for CAS.
    expected_revision: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobProfileDeleteInput {
    /// Profile name to delete.
    name: String,
    /// Expected current revision for CAS.
    expected_revision: u64,
}

/// Schema source for tools that accept no parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeerkatMobNoParamsInput {}

const fn default_limit() -> usize {
    100
}

/// Single source of truth for every public MCP tool exposed by this surface.
///
/// Each entry carries the advertised name, its description, and a function that
/// produces the `inputSchema` JSON. Every entry's schema derives from
/// `schema_for!` (via [`typed_schema`]) over a typed input struct; no entry
/// carries a hand-authored `json!` literal (pinned by the
/// `public_tool_schemas_are_typed_not_handwritten` gate). Both surfaces —
/// [`public_tool_names`] (the routing roster gated on by the unified MCP server)
/// and [`public_tools_list`] (the advertised catalog) — are derived from this
/// table so they cannot drift.
/// The dispatch match in [`handle_public_tools_call`] is pinned to this table by
/// the `public_tool_surfaces_have_no_drift` parity test via `DISPATCH_TOOL_NAMES`.
struct PublicTool {
    name: &'static str,
    description: &'static str,
    schema: fn() -> Value,
}

fn typed_schema<T: JsonSchema>() -> Value {
    // K1: ONE infallible schema generator (the core schema module owns the
    // tool-input schema contract) — no fail-open `{"type": "object"}` null
    // schema fallback.
    meerkat_core::schema::tool_input_schema_for::<T>()
}

static PUBLIC_TOOLS: &[PublicTool] = &[
    PublicTool {
        name: "meerkat_mob_create",
        description: "Create a mob from a typed public definition.",
        schema: typed_schema::<MobCreateParams>,
    },
    PublicTool {
        name: "meerkat_mob_list",
        description: "List active mobs, and under `quarantined` the persisted mobs whose stores did not restore.",
        schema: typed_schema::<MeerkatMobNoParamsInput>,
    },
    PublicTool {
        name: "meerkat_mob_status",
        description: "Get lifecycle status for one mob.",
        schema: typed_schema::<MeerkatMobIdInput>,
    },
    PublicTool {
        name: "meerkat_mob_lifecycle",
        description: "Apply a lifecycle action to a mob.",
        schema: typed_schema::<MobLifecycleParams>,
    },
    PublicTool {
        name: "meerkat_mob_spawn",
        description: "Spawn one member into a mob.",
        schema: typed_schema::<MeerkatMobSpawnInput>,
    },
    PublicTool {
        name: "meerkat_mob_spawn_many",
        description: "Spawn multiple members into a mob.",
        schema: typed_schema::<MeerkatMobSpawnManyInput>,
    },
    PublicTool {
        name: "meerkat_mob_retire",
        description: "Retire a mob member. The answer's reporting_members names the members that reported their work to it: each is refused until it is released (meerkat_mob_release_member).",
        schema: typed_schema::<MeerkatMobMemberInput>,
    },
    PublicTool {
        name: "meerkat_mob_release_member",
        description: "Release an idle mob member's live session in this process. The member stays seated on its session and its next delivery wakes it, as its own operation owner. A member with work in flight is refused and nothing is interrupted. With expected_session_id the member is released only while it is on that session; when the seat's occupant is on another session, or the seat is empty, the call releases nobody and does nothing else (release is stale). A member that holds the seat and has no session (a peer-only member, or a member whose retire is under way) cannot be matched: the call is refused with the capability-unavailable error and releases nobody; a caller that is refused reads the seat again. A read of the seat that fails is answered as an error, never as stale. The answer's release says what the call did to the member (released, nothing_to_release, stale) and session_id is that member's session; reporting_members names the members that reported their work to it: each is refused until it is released too. mob_kept is true when the release recorded that the member's mob stands although the session of the member that created it is archived; keep_not_recorded says why when the call went on to the keep and did not record it: on a mob that is running the release made again, without expected_session_id, records it.",
        schema: typed_schema::<MeerkatMobReleaseMemberInput>,
    },
    PublicTool {
        name: "meerkat_mob_respawn",
        description: "Respawn a mob member with topology restore. A worker's successor starts on a new session: the mobs its earlier session created and its delegates are not carried over and end each at its next load, at the latest the next start of the host.",
        schema: typed_schema::<MeerkatMobRespawnInput>,
    },
    PublicTool {
        name: "meerkat_mob_wire",
        description: "Wire a mob member to a local peer or typed external binding.",
        schema: typed_schema::<MeerkatMobWireInput>,
    },
    PublicTool {
        name: "meerkat_mob_wire_members_batch",
        description: "Wire multiple local mob-member pairs in one batch.",
        schema: typed_schema::<MeerkatMobWireMembersBatchInput>,
    },
    PublicTool {
        name: "meerkat_mob_unwire",
        description: "Remove a mob wiring relationship.",
        schema: typed_schema::<MeerkatMobUnwireInput>,
    },
    PublicTool {
        name: "meerkat_mob_member_send",
        description: "Deliver host-owned work to a specific mob member.",
        schema: typed_schema::<MobMemberSendParams>,
    },
    PublicTool {
        name: "meerkat_mob_append_system_context",
        description: "Stage system context for a specific mob member session.",
        schema: typed_schema::<MeerkatMobAppendSystemContextInput>,
    },
    PublicTool {
        name: "meerkat_mob_events",
        description: "Read mob event history by cursor.",
        schema: typed_schema::<MeerkatMobEventsInput>,
    },
    PublicTool {
        name: "meerkat_mob_flows",
        description: "List flows defined for a mob.",
        schema: typed_schema::<MeerkatMobIdInput>,
    },
    PublicTool {
        name: "meerkat_mob_flow_run",
        description: "Start a mob flow run.",
        schema: typed_schema::<MeerkatMobFlowRunInput>,
    },
    PublicTool {
        name: "meerkat_workgraph_flow_launch",
        description: "Durably bind a WorkGraph item to one exact Mob Flow run, then launch and reconcile it.",
        schema: typed_schema::<MeerkatWorkGraphFlowLaunchInput>,
    },
    PublicTool {
        name: "meerkat_workgraph_flow_reconcile",
        description: "Resume a durable WorkGraph-to-Flow execution binding and project any authorized terminal effects.",
        schema: typed_schema::<MeerkatWorkGraphFlowReconcileInput>,
    },
    PublicTool {
        name: "meerkat_workgraph_flow_binding_get",
        description: "Read one redacted typed WorkGraph-to-Flow execution linkage without exposing activation parameters or execution principals.",
        schema: typed_schema::<MeerkatWorkGraphFlowBindingGetInput>,
    },
    PublicTool {
        name: "meerkat_workgraph_flow_binding_list",
        description: "List redacted typed WorkGraph-to-Flow execution linkages, optionally restricted to one work item or the current supersession head.",
        schema: typed_schema::<MeerkatWorkGraphFlowBindingListInput>,
    },
    PublicTool {
        name: "meerkat_workgraph_flow_abandon_uncertain",
        description: "Terminalize an ambiguous pre-realization WorkGraph Flow launch after the bridge proves that its deterministic run is absent. Realization quarantines fail closed and cannot be caller-overridden. A retry must use a superseding binding.",
        schema: typed_schema::<MeerkatWorkGraphFlowAbandonUncertainInput>,
    },
    PublicTool {
        name: "meerkat_mob_run",
        description: "Invoke a mob as a typed callable run.",
        schema: typed_schema::<MeerkatMobRunInput>,
    },
    PublicTool {
        name: "meerkat_mob_flow_status",
        description: "Read status for a mob flow run.",
        schema: typed_schema::<MeerkatMobRunIdInput>,
    },
    PublicTool {
        name: "meerkat_mob_run_result",
        description: "Read the typed output envelope for a mob run.",
        schema: typed_schema::<MeerkatMobRunIdInput>,
    },
    PublicTool {
        name: "meerkat_mob_flow_cancel",
        description: "Cancel a mob flow run.",
        schema: typed_schema::<MeerkatMobRunIdInput>,
    },
    PublicTool {
        name: "meerkat_mob_force_cancel",
        description: "Force-cancel a mob member.",
        schema: typed_schema::<MeerkatMobMemberInput>,
    },
    PublicTool {
        name: "meerkat_mob_wait_kickoff",
        description: "Wait for autonomous kickoff turns to complete.",
        schema: typed_schema::<MeerkatMobWaitKickoffInput>,
    },
    PublicTool {
        name: "meerkat_mob_wait_ready",
        description: "Wait for mob members to become startup-ready for orchestration.",
        schema: typed_schema::<MeerkatMobWaitReadyInput>,
    },
    PublicTool {
        name: "meerkat_mob_profile_create",
        description: "Create a new realm profile for spawning mob members.",
        schema: typed_schema::<MeerkatMobProfileCreateInput>,
    },
    PublicTool {
        name: "meerkat_mob_profile_get",
        description: "Get a realm profile by name.",
        schema: typed_schema::<MeerkatMobProfileNameInput>,
    },
    PublicTool {
        name: "meerkat_mob_profile_list",
        description: "List all realm profiles.",
        schema: typed_schema::<MeerkatMobNoParamsInput>,
    },
    PublicTool {
        name: "meerkat_mob_profile_update",
        description: "Update a realm profile with CAS revision check.",
        schema: typed_schema::<MeerkatMobProfileUpdateInput>,
    },
    PublicTool {
        name: "meerkat_mob_profile_delete",
        description: "Delete a realm profile.",
        schema: typed_schema::<MeerkatMobProfileDeleteInput>,
    },
    // ─── Phase-7 multi-host OBSERVATION tools (SD-4) ─────────────────────
    // Deliberate absences, recorded as intent — the first deliberate
    // asymmetry in the otherwise near-full `meerkat_mob_*` mirror:
    // - NO host/grant admin tools (`meerkat_mob_bind_host` / `revoke_host` /
    //   the grant family): MCP servers are routinely wired into agent tool
    //   contexts, and an LLM-reachable `AdminHost`/`AdminGrants` mutation is
    //   a plane-(b) escalation vector (SD-4). Unknown names fail closed.
    // - NO `meerkat_mob_member_live_*` tools: live channels are
    //   console/operator-only (§16.9).
    // - NO drive verb for route installs — the drain is actor-owned on
    //   EVERY surface (DEC-P7B-16); this is the read projection only.
    PublicTool {
        name: "meerkat_mob_member_history",
        description: "Read a mob member transcript page by identity (local or placed).",
        schema: typed_schema::<meerkat_contracts::wire::MobMemberHistoryParams>,
    },
    PublicTool {
        name: "meerkat_mob_hosts",
        description: "List bound member hosts with capabilities for one mob.",
        schema: typed_schema::<MeerkatMobIdInput>,
    },
    PublicTool {
        name: "meerkat_mob_route_installs",
        description: "Read outstanding cross-host route-install obligations for one mob.",
        schema: typed_schema::<MeerkatMobIdInput>,
    },
];

pub fn public_tool_names() -> Vec<&'static str> {
    PUBLIC_TOOLS.iter().map(|tool| tool.name).collect()
}

pub fn public_tools_list() -> Vec<Value> {
    PUBLIC_TOOLS
        .iter()
        .map(|entry| tool_json(entry.name, entry.description, (entry.schema)()))
        .collect()
}

pub fn public_tools_list_without_workgraph() -> Vec<Value> {
    PUBLIC_TOOLS
        .iter()
        .filter(|entry| !entry.name.starts_with("meerkat_workgraph_flow_"))
        .map(|entry| tool_json(entry.name, entry.description, (entry.schema)()))
        .collect()
}

/// Wrap a structured payload in the MCP text-content envelope.
///
/// Serialization is a TRUE fault: a payload that fails to serialize must surface
/// as an error, never as an empty-text content envelope masquerading as success.
pub fn wrap_public_tool_payload(payload: Value) -> Result<Value, String> {
    let text = serde_json::to_string(&payload)
        .map_err(|err| format!("Failed to serialize tool payload: {err}"))?;
    Ok(json!({
        "content": [{
            "type": "text",
            "text": text
        }]
    }))
}

/// Tool names matched by the dispatch arms in [`handle_public_tools_call`].
///
/// This MUST mirror the match arms below exactly: adding, removing, or renaming
/// an arm requires updating this slice. The `public_tool_surfaces_have_no_drift`
/// parity test pins this slice against the [`PUBLIC_TOOLS`] table and the
/// advertised [`public_tools_list`] catalog, so any drift fails the build.
#[cfg(test)]
const DISPATCH_TOOL_NAMES: &[&str] = &[
    "meerkat_mob_create",
    "meerkat_mob_list",
    "meerkat_mob_status",
    "meerkat_mob_lifecycle",
    "meerkat_mob_spawn",
    "meerkat_mob_spawn_many",
    "meerkat_mob_retire",
    "meerkat_mob_release_member",
    "meerkat_mob_respawn",
    "meerkat_mob_wire",
    "meerkat_mob_wire_members_batch",
    "meerkat_mob_unwire",
    "meerkat_mob_member_send",
    "meerkat_mob_append_system_context",
    "meerkat_mob_events",
    "meerkat_mob_flows",
    "meerkat_mob_flow_run",
    "meerkat_workgraph_flow_launch",
    "meerkat_workgraph_flow_reconcile",
    "meerkat_workgraph_flow_binding_get",
    "meerkat_workgraph_flow_binding_list",
    "meerkat_workgraph_flow_abandon_uncertain",
    "meerkat_mob_run",
    "meerkat_mob_flow_status",
    "meerkat_mob_run_result",
    "meerkat_mob_flow_cancel",
    "meerkat_mob_force_cancel",
    "meerkat_mob_wait_kickoff",
    "meerkat_mob_wait_ready",
    "meerkat_mob_profile_create",
    "meerkat_mob_profile_get",
    "meerkat_mob_profile_list",
    "meerkat_mob_profile_update",
    "meerkat_mob_profile_delete",
    "meerkat_mob_member_history",
    "meerkat_mob_hosts",
    "meerkat_mob_route_installs",
];

pub async fn handle_public_tools_call(
    state: &Arc<MobMcpState>,
    name: &str,
    arguments: &Value,
) -> Result<Value, McpToolError> {
    // Arguments that use a key the JSON layer reserves for itself, or that
    // nest deeper than a value is kept, are refused where the call enters,
    // whatever the tool: a value with such a key is not read back as it was
    // written, a value nested near the depth the layer reads is kept in a
    // document that cannot be read back, and a call's arguments carry
    // values that are kept (a flow's parameters, a definition).
    if let Some(found) = meerkat_core::JsonEntryFault::in_json_value(arguments) {
        return Err(McpToolError::invalid_params(format!(
            "invalid arguments: the arguments use {found}; the call was not run"
        )));
    }
    state.start_workgraph_flow_reconciler();
    match name {
        "meerkat_mob_create" => {
            let input: MobCreateParams = parse_args(arguments)?;
            let definition = decode_public_mob_definition(input.definition).map_err(|error| {
                McpToolError::invalid_params(format!("invalid mob definition: {error}"))
            })?;
            let mob_id = state
                .mob_create_definition(definition)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "mob_id": mob_id }))
        }
        "meerkat_mob_list" => {
            // Status is projected through the typed wire contract
            // (`WireMobLifecycleStatus`), never via Display-string folklore,
            // from one inventory read that also names the quarantined mobs.
            let inventory = state
                .mob_inventory()
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!(crate::wire_mob_list_result(&inventory)))
        }
        "meerkat_mob_status" => {
            let input: MeerkatMobIdInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let status = state
                .mob_status(&mob_id)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            // A mob whose actor has stopped answers its typed failure as the
            // error above, so a status row carries none.
            Ok(json!(meerkat_contracts::MobStatusResult {
                mob_id: mob_id.to_string(),
                status: crate::wire_mob_lifecycle_status(status),
                failure: None,
            }))
        }
        "meerkat_mob_lifecycle" => {
            let input: MobLifecycleParams = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let reports = state
                .mob_lifecycle_action(&mob_id, input.action)
                .await
                .map_err(|err| McpToolError::from_mob_destroy(&err))?;
            let destroy_report = reports
                .destroy_report
                .as_ref()
                .map(meerkat_contracts::WireMobDestroyReport::from);
            let stop_report = reports
                .stop_report
                .map(|report| {
                    serde_json::to_value(&report).map_err(|err| {
                        McpToolError::internal(format!("stop report serialize: {err}"))
                    })
                })
                .transpose()?;
            Ok(json!(MobLifecycleResult {
                mob_id: mob_id.to_string(),
                action: input.action,
                ok: true,
                destroy_report,
                stop_report,
            }))
        }
        "meerkat_mob_spawn" => {
            let input: MeerkatMobSpawnInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let spec = build_spawn_spec(
                input.profile,
                input.agent_identity.clone(),
                input.initial_message,
                input.runtime_mode,
                input.backend,
                input.binding,
                input.labels,
                input.context,
                input.additional_instructions,
                input.auth_binding,
                input.placement,
                input.kickoff_notices,
            )?;
            let spawn_result = state
                .mob_spawn_spec(&mob_id, spec)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!(spawn_result_payload(&mob_id, &spawn_result)))
        }
        "meerkat_mob_spawn_many" => {
            let input: MeerkatMobSpawnManyInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let specs = input
                .specs
                .into_iter()
                .map(|spec| {
                    build_spawn_spec(
                        spec.profile,
                        spec.agent_identity,
                        spec.initial_message,
                        spec.runtime_mode,
                        spec.backend,
                        spec.binding,
                        spec.labels,
                        spec.context,
                        spec.additional_instructions,
                        spec.auth_binding,
                        spec.placement,
                        spec.kickoff_notices,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            let results = state
                .mob_spawn_many(&mob_id, specs)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!(meerkat_contracts::MobSpawnManyResult {
                results: results
                    .into_iter()
                    .map(
                        |result: Result<
                            meerkat_mob::SpawnResult,
                            meerkat_mob::MobSpawnManyFailure,
                        >| match result {
                            Ok(spawn_result) => {
                                let identity = spawn_result.agent_identity.to_string();
                                meerkat_contracts::MobSpawnManyResultEntry::spawned(
                                    identity.clone(),
                                    WireMemberRef::encode(mob_id.as_str(), &identity),
                                )
                            }
                            Err(error) => meerkat_contracts::MobSpawnManyResultEntry::failed_with_error_details(
                                error.cause(),
                                error.to_string(),
                                error.error().wire_error_code(),
                                error.error().structured_data(),
                            ),
                        },
                    )
                    .collect(),
            }))
        }
        "meerkat_mob_retire" => {
            let input: MeerkatMobMemberInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let reporting = state
                .mob_retire_reporting(
                    &mob_id,
                    meerkat_mob::AgentIdentity::from(input.agent_identity.as_str()),
                )
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!(meerkat_contracts::MobRetireMemberResult::new(
                true,
                reporting_members_wire(reporting),
            )))
        }
        "meerkat_mob_release_member" => {
            let input: MeerkatMobReleaseMemberInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let identity = meerkat_mob::AgentIdentity::from(input.agent_identity.as_str());
            let released = state
                .mob_release_member_expecting_wire(
                    &mob_id,
                    &identity,
                    input.expected_session_id.as_deref(),
                )
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!(
                released.into_wire(input.mob_id, input.agent_identity)
            ))
        }
        "meerkat_mob_respawn" => {
            let input: MeerkatMobRespawnInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let initial_message = input
                .initial_message
                .map(content_input_from_wire)
                .transpose()?;
            match state
                .mob_respawn(
                    &mob_id,
                    meerkat_mob::AgentIdentity::from(input.agent_identity.as_str()),
                    initial_message,
                )
                .await
            {
                Ok(receipt) => Ok(json!(meerkat_contracts::MobRespawnResult {
                    status: meerkat_contracts::WireMobRespawnOutcome::Completed,
                    receipt: respawn_receipt_payload(&mob_id, &receipt),
                    failed_peer_ids: Vec::new(),
                })),
                Err(meerkat_mob::MobRespawnError::TopologyRestoreFailed {
                    receipt,
                    failed_peer_ids,
                }) => Ok(json!(meerkat_contracts::MobRespawnResult {
                    status: meerkat_contracts::WireMobRespawnOutcome::TopologyRestoreFailed,
                    receipt: respawn_receipt_payload(&mob_id, &receipt),
                    failed_peer_ids: failed_peer_ids
                        .iter()
                        .map(std::string::ToString::to_string)
                        .collect::<Vec<_>>(),
                })),
                Err(err) => Err(McpToolError::from_mob_respawn(&err)),
            }
        }
        "meerkat_mob_wire" => {
            let input: MeerkatMobWireInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let target = wire_peer_target_from_wire(input.peer);
            state
                .mob_wire(
                    &mob_id,
                    meerkat_mob::AgentIdentity::from(input.member.as_str()),
                    target,
                )
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "wired": true }))
        }
        "meerkat_mob_wire_members_batch" => {
            let input: MeerkatMobWireMembersBatchInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let edges = input
                .edges
                .into_iter()
                .map(|edge| {
                    (
                        meerkat_mob::AgentIdentity::from(edge.a.as_str()),
                        meerkat_mob::AgentIdentity::from(edge.b.as_str()),
                    )
                })
                .collect::<Vec<_>>();
            let report = state
                .mob_wire_members_batch(&mob_id, edges)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!(report))
        }
        "meerkat_mob_unwire" => {
            let input: MeerkatMobUnwireInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let target = unwire_peer_target_from_wire(input.peer)?;
            state
                .mob_unwire(
                    &mob_id,
                    meerkat_mob::AgentIdentity::from(input.member.as_str()),
                    target,
                )
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "unwired": true }))
        }
        "meerkat_mob_member_send" => {
            let input: MobMemberSendParams = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let content = content_input_from_wire(input.content)?;
            if let Some(key) = input.idempotency_key.as_deref() {
                if input.render_metadata.is_some() {
                    return Err(McpToolError::invalid_params(
                        "render_metadata does not combine with idempotency_key",
                    ));
                }
                let identity = meerkat_mob::AgentIdentity::from(input.agent_identity.as_str());
                let continuation = state
                    .mob_member_send_keyed(
                        &mob_id,
                        identity.clone(),
                        content,
                        input.handling_mode.into(),
                        key,
                    )
                    .await
                    .map_err(|err| McpToolError::from_mob(&err))?;
                return Ok(json!({
                    "mob_id": mob_id,
                    "agent_identity": identity,
                    "member_ref": meerkat_contracts::WireMemberRef::encode(
                        mob_id.as_str(),
                        identity.as_ref(),
                    ),
                    "handling_mode": input.handling_mode,
                    "continuation": continuation,
                }));
            }
            let receipt = state
                .mob_member_send(
                    &mob_id,
                    meerkat_mob::AgentIdentity::from(input.agent_identity.as_str()),
                    content,
                    input.handling_mode.into(),
                    input.render_metadata.map(Into::into),
                )
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            let mut answer = json!({
                "mob_id": mob_id,
                "agent_identity": receipt.identity,
                "member_ref": meerkat_contracts::WireMemberRef::encode(
                    mob_id.as_str(),
                    receipt.identity.as_ref(),
                ),
                "handling_mode": input.handling_mode,
            });
            // The input the member's runtime admitted, when it did before
            // the send answered.
            if let Some(admission) = receipt.admission.as_ref() {
                answer["admission"] =
                    json!(meerkat_contracts::WireMemberInputAdmission::from(admission));
            }
            Ok(answer)
        }
        "meerkat_mob_append_system_context" => {
            let input: MeerkatMobAppendSystemContextInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let agent_identity = meerkat_mob::AgentIdentity::from(input.agent_identity.as_str());
            let (_bridge_session_id, result) = state
                .mob_append_system_context(
                    &mob_id,
                    &agent_identity,
                    meerkat_core::service::AppendSystemContextRequest {
                        content: meerkat_core::lifecycle::run_primitive::CoreRenderable::text(
                            input.text,
                        ),
                        source: input.source,
                        idempotency_key: input.idempotency_key,
                    },
                )
                .await
                .map_err(|err| McpToolError::from_mob_append_system_context(&err))?;
            Ok(json!({
                "mob_id": mob_id,
                "agent_identity": agent_identity,
                "status": result.status,
            }))
        }
        "meerkat_mob_events" => {
            let input: MeerkatMobEventsInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let events = state
                .mob_events(&mob_id, input.after_cursor, input.limit)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "events": events }))
        }
        "meerkat_mob_flows" => {
            let input: MeerkatMobIdInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let flows = state
                .mob_list_flows(&mob_id)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "mob_id": mob_id, "flows": flows }))
        }
        "meerkat_mob_flow_run" => {
            let input: MeerkatMobFlowRunInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let run_id = state
                .mob_run_flow(
                    &mob_id,
                    meerkat_mob::FlowId::from(input.flow_id.as_str()),
                    input.params,
                )
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "run_id": run_id }))
        }
        "meerkat_workgraph_flow_launch" => {
            let input: MeerkatWorkGraphFlowLaunchInput = parse_args(arguments)?;
            let namespace = input
                .namespace
                .map(meerkat::WorkNamespace::new)
                .transpose()
                .map_err(|error| McpToolError::invalid_params(error.to_string()))?;
            let supersedes = input
                .supersedes
                .map(meerkat::WorkExecutionBindingId::new)
                .transpose()
                .map_err(|error| McpToolError::invalid_params(error.to_string()))?;
            let result = state
                .launch_workgraph_flow(crate::LaunchWorkGraphFlowRequest {
                    work_item_id: meerkat::WorkItemId::new(input.work_item_id)
                        .map_err(|error| McpToolError::invalid_params(error.to_string()))?,
                    realm_id: input.realm_id,
                    namespace,
                    expected_item_revision: input.expected_item_revision,
                    mob_id: parse_mob_id(&input.mob_id)?,
                    flow_id: meerkat_mob::FlowId::from(input.flow_id.as_str()),
                    activation_params: input.params,
                    idempotency_key: input.idempotency_key,
                    supersedes,
                })
                .await
                .map_err(|error| McpToolError::from_workgraph_flow(&error))?;
            workgraph_flow_result_payload(
                result.binding,
                result.run,
                result.item,
                result.evidence_projected,
                result.work_item_closed,
            )
        }
        "meerkat_workgraph_flow_reconcile" => {
            let input: MeerkatWorkGraphFlowReconcileInput = parse_args(arguments)?;
            let namespace = input
                .namespace
                .map(meerkat::WorkNamespace::new)
                .transpose()
                .map_err(|error| McpToolError::invalid_params(error.to_string()))?;
            let result = state
                .reconcile_workgraph_flow(
                    input.realm_id,
                    namespace,
                    meerkat::WorkExecutionBindingId::new(input.binding_id)
                        .map_err(|error| McpToolError::invalid_params(error.to_string()))?,
                )
                .await
                .map_err(|error| McpToolError::from_workgraph_flow(&error))?;
            workgraph_flow_result_payload(
                result.binding,
                result.run,
                result.item,
                result.evidence_projected,
                result.work_item_closed,
            )
        }
        "meerkat_workgraph_flow_binding_get" => {
            let input: MeerkatWorkGraphFlowBindingGetInput = parse_args(arguments)?;
            state
                .authorize_workgraph_flow_realm(input.realm_id.as_deref())
                .map_err(|error| McpToolError::from_mob(&error))?;
            let namespace = input
                .namespace
                .map(meerkat::WorkNamespace::new)
                .transpose()
                .map_err(|error| McpToolError::invalid_params(error.to_string()))?;
            let service = state.workgraph_service.as_ref().ok_or_else(|| {
                McpToolError::capability_unavailable(
                    "WorkGraph service is not configured for this mob surface".to_string(),
                )
            })?;
            let binding = service
                .execution_binding(
                    input.realm_id,
                    namespace,
                    meerkat::WorkExecutionBindingId::new(input.binding_id)
                        .map_err(|error| McpToolError::invalid_params(error.to_string()))?,
                )
                .await
                .map_err(|error| McpToolError::from_workgraph(&error))?;
            state
                .authorize_workgraph_flow_binding_read(&binding)
                .await
                .map_err(|error| McpToolError::from_mob(&error))?;
            Ok(json!({ "binding": workgraph_flow_binding_view(&binding)? }))
        }
        "meerkat_workgraph_flow_binding_list" => {
            let input: MeerkatWorkGraphFlowBindingListInput = parse_args(arguments)?;
            state
                .authorize_workgraph_flow_binding_list(input.realm_id.as_deref())
                .map_err(|error| McpToolError::from_mob(&error))?;
            let namespace = input
                .namespace
                .map(meerkat::WorkNamespace::new)
                .transpose()
                .map_err(|error| McpToolError::invalid_params(error.to_string()))?;
            let item_id = input
                .work_item_id
                .map(meerkat::WorkItemId::new)
                .transpose()
                .map_err(|error| McpToolError::invalid_params(error.to_string()))?;
            let service = state.workgraph_service.as_ref().ok_or_else(|| {
                McpToolError::capability_unavailable(
                    "WorkGraph service is not configured for this mob surface".to_string(),
                )
            })?;
            let bindings = service
                .execution_bindings(meerkat::WorkExecutionBindingFilter {
                    realm_id: input.realm_id,
                    namespace,
                    item_id,
                    current_only: input.current_only,
                    limit: input.limit,
                })
                .await
                .map_err(|error| McpToolError::from_workgraph(&error))?;
            let bindings = bindings
                .iter()
                .map(workgraph_flow_binding_view)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({ "bindings": bindings }))
        }
        "meerkat_workgraph_flow_abandon_uncertain" => {
            let input: MeerkatWorkGraphFlowAbandonUncertainInput = parse_args(arguments)?;
            let namespace = input
                .namespace
                .map(meerkat::WorkNamespace::new)
                .transpose()
                .map_err(|error| McpToolError::invalid_params(error.to_string()))?;
            let result = state
                .abandon_uncertain_workgraph_flow(crate::AbandonUncertainWorkGraphFlowRequest {
                    binding_id: meerkat::WorkExecutionBindingId::new(input.binding_id)
                        .map_err(|error| McpToolError::invalid_params(error.to_string()))?,
                    realm_id: input.realm_id,
                    namespace,
                    expected_binding_revision: input.expected_binding_revision,
                    detail: input.detail,
                })
                .await
                .map_err(|error| McpToolError::from_workgraph_flow(&error))?;
            Ok(json!({
                "binding": workgraph_flow_binding_view(&result.binding)?,
                "item": result.item,
                "evidence_projected": result.evidence_projected,
            }))
        }
        "meerkat_mob_run" => {
            let input: MeerkatMobRunInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let params = bind_prompt_param(input.params, input.prompt)?;
            let flow_id = meerkat_mob::FlowId::from(input.flow_id.as_deref().unwrap_or("main"));
            let run_id = state
                .mob_run_flow(&mob_id, flow_id, params)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "run_id": run_id }))
        }
        "meerkat_mob_flow_status" => {
            let input: MeerkatMobRunIdInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let run_id = parse_run_id(&input.run_id)?;
            let run = state
                .mob_flow_status(&mob_id, run_id.clone())
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            let run = meerkat_mob::MobRun::public_flow_status_run_value(run.as_ref())
                .map_err(|err| McpToolError::from_mob(&err))?;
            let execution_binding = state
                .workgraph_execution_binding_for_flow_run(&mob_id, &run_id)
                .await
                .map_err(|error| McpToolError::from_mob(&error))?
                .as_ref()
                .map(workgraph_execution_binding_view)
                .transpose()
                .map_err(|error| McpToolError::from_mob(&error))?;
            serde_json::to_value(meerkat_contracts::MobFlowStatusResult {
                run,
                execution_binding,
            })
            .map_err(|err| McpToolError::invalid_params(err.to_string()))
        }
        "meerkat_mob_run_result" => {
            let input: MeerkatMobRunIdInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let run_id = parse_run_id(&input.run_id)?;
            let run = state
                .mob_flow_status(&mob_id, run_id)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            let mut run = meerkat_mob::MobRun::public_run_result_value(run.as_ref())
                .map_err(|err| McpToolError::from_mob(&err))?;
            // Same accounting the RPC and CLI run-result surfaces attach, on
            // the same terminal-only condition: this is the surface an
            // agent-driven auditor reads, and it is polled, so a mid-run
            // collection would both cost a read per member and report totals
            // for an unfinished run. A collection failure omits the block
            // rather than failing the tool call.
            if let Some(envelope) = run.as_mut()
                && envelope.status.is_terminal()
                && let Ok(accounting) = state.mob_run_accounting(&mob_id).await
            {
                envelope.accounting = Some(accounting);
            }
            serde_json::to_value(meerkat_contracts::MobRunResult { run })
                .map_err(|err| McpToolError::invalid_params(err.to_string()))
        }
        "meerkat_mob_flow_cancel" => {
            let input: MeerkatMobRunIdInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let run_id = parse_run_id(&input.run_id)?;
            state
                .mob_cancel_flow(&mob_id, run_id)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "canceled": true }))
        }
        "meerkat_mob_force_cancel" => {
            let input: MeerkatMobMemberInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            state
                .mob_force_cancel(
                    &mob_id,
                    meerkat_mob::AgentIdentity::from(input.agent_identity.as_str()),
                )
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "cancelled": true }))
        }
        "meerkat_mob_wait_kickoff" => {
            let input: MeerkatMobWaitKickoffInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let member_ids = input.member_ids.map(|ids| {
                ids.into_iter()
                    .map(|member_id| meerkat_mob::AgentIdentity::from(member_id.as_str()))
                    .collect::<Vec<_>>()
            });
            let members = state
                .mob_wait_kickoff(&mob_id, member_ids, input.timeout_ms)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "members": members }))
        }
        "meerkat_mob_wait_ready" => {
            let input: MeerkatMobWaitReadyInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let member_ids = input.member_ids.map(|ids| {
                ids.into_iter()
                    .map(|member_id| meerkat_mob::AgentIdentity::from(member_id.as_str()))
                    .collect::<Vec<_>>()
            });
            let members = state
                .mob_wait_ready(&mob_id, member_ids, input.timeout_ms)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({ "members": members }))
        }
        "meerkat_mob_profile_create" => {
            let input: MeerkatMobProfileCreateInput = parse_args(arguments)?;
            let profile = decode_public_profile_input(input.profile)?;
            let stored = state
                .realm_profile_create(&input.name, &profile)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            serde_json::to_value(meerkat_mob::stored_realm_profile_to_wire(&stored))
                .map_err(|err| McpToolError::invalid_params(err.to_string()))
        }
        "meerkat_mob_profile_get" => {
            let input: MeerkatMobProfileNameInput = parse_args(arguments)?;
            match state.realm_profile_get(&input.name).await {
                Ok(Some(stored)) => {
                    serde_json::to_value(meerkat_mob::stored_realm_profile_to_wire(&stored))
                        .map_err(|err| McpToolError::invalid_params(err.to_string()))
                }
                Ok(None) => serde_json::to_value(meerkat_contracts::MobProfileLookupResult {
                    not_found: true,
                    name: input.name,
                    profile: None,
                    revision: None,
                    created_at: None,
                    updated_at: None,
                })
                .map_err(|err| McpToolError::invalid_params(err.to_string())),
                Err(err) => Err(McpToolError::from_mob(&err)),
            }
        }
        "meerkat_mob_profile_list" => {
            let profiles = state
                .realm_profile_list()
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            let profiles = profiles
                .iter()
                .map(meerkat_mob::stored_realm_profile_to_wire)
                .collect();
            serde_json::to_value(meerkat_contracts::MobProfileListResult { profiles })
                .map_err(|err| McpToolError::invalid_params(err.to_string()))
        }
        "meerkat_mob_profile_update" => {
            let input: MeerkatMobProfileUpdateInput = parse_args(arguments)?;
            let profile = decode_public_profile_input(input.profile)?;
            let stored = state
                .realm_profile_update(&input.name, &profile, input.expected_revision)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            serde_json::to_value(meerkat_mob::stored_realm_profile_to_wire(&stored))
                .map_err(|err| McpToolError::invalid_params(err.to_string()))
        }
        "meerkat_mob_profile_delete" => {
            let input: MeerkatMobProfileDeleteInput = parse_args(arguments)?;
            let deleted = state
                .realm_profile_delete(&input.name, input.expected_revision)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            Ok(json!({"name": deleted.name, "deleted_revision": deleted.revision}))
        }
        "meerkat_mob_member_history" => {
            let input: meerkat_contracts::wire::MobMemberHistoryParams = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let result = state
                .mob_member_history(
                    &mob_id,
                    meerkat_mob::AgentIdentity::from(input.agent_identity.as_str()),
                    input.from_index,
                    input.limit,
                )
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            serde_json::to_value(result)
                .map_err(|err| McpToolError::internal(format!("member history serialize: {err}")))
        }
        "meerkat_mob_hosts" => {
            let input: MeerkatMobIdInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let result = state
                .mob_hosts(&mob_id)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            serde_json::to_value(result)
                .map_err(|err| McpToolError::internal(format!("hosts serialize: {err}")))
        }
        "meerkat_mob_route_installs" => {
            let input: MeerkatMobIdInput = parse_args(arguments)?;
            let mob_id = parse_mob_id(&input.mob_id)?;
            let result = state
                .mob_route_installs(&mob_id)
                .await
                .map_err(|err| McpToolError::from_mob(&err))?;
            serde_json::to_value(result)
                .map_err(|err| McpToolError::internal(format!("route installs serialize: {err}")))
        }
        _ => Err(McpToolError::method_not_found(format!(
            "Method not found: {name}"
        ))),
    }
}

fn tool_json(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema
    })
}

fn workgraph_flow_result_payload(
    binding: meerkat::WorkExecutionBinding,
    run: Option<meerkat_mob::MobRun>,
    item: meerkat::WorkItem,
    evidence_projected: bool,
    work_item_closed: bool,
) -> Result<Value, McpToolError> {
    let run = meerkat_mob::MobRun::public_flow_status_run_value(run.as_ref())
        .map_err(|error| McpToolError::from_mob(&error))?;
    Ok(json!({
        "binding": workgraph_flow_binding_view(&binding)?,
        "run": run,
        "item": item,
        "evidence_projected": evidence_projected,
        "work_item_closed": work_item_closed,
    }))
}

fn workgraph_flow_binding_view(
    binding: &meerkat::WorkExecutionBinding,
) -> Result<meerkat_contracts::WireWorkGraphFlowExecutionBinding, McpToolError> {
    workgraph_execution_binding_view(binding).map_err(|error| McpToolError::from_mob(&error))
}

fn parse_args<T: DeserializeOwned>(arguments: &Value) -> Result<T, McpToolError> {
    serde_json::from_value(arguments.clone())
        .map_err(|error| McpToolError::invalid_params(format!("invalid arguments: {error}")))
}

/// Decode the `profile` argument of the realm profile tools: the public
/// profile input, decoded as the agent profile tools decode it, and
/// `auth_binding`, the one key these tools take beside it, read as the stored
/// profile's own field. The public input is closed, so any other field fails
/// the parse, naming the field.
fn decode_public_profile_input(mut profile: Value) -> Result<meerkat_mob::Profile, McpToolError> {
    let invalid = |error: serde_json::Error| {
        McpToolError::invalid_params(format!("invalid arguments: {error}"))
    };
    let auth_binding = match profile
        .as_object_mut()
        .and_then(|fields| fields.remove("auth_binding"))
    {
        Some(binding) => serde_json::from_value::<Option<meerkat_core::AuthBindingRef>>(binding)
            .map_err(invalid)?,
        None => None,
    };
    let input: MobProfileInput = serde_json::from_value(profile).map_err(invalid)?;
    let mut profile = crate::decode_public_profile(input)
        .map_err(|error| McpToolError::invalid_params(format!("invalid profile: {error}")))?;
    profile.auth_binding = auth_binding;
    Ok(profile)
}

/// The wire form of the members a retire or a release leaves refused until
/// each is released.
fn reporting_members_wire(
    reporting: Vec<(meerkat_mob::MobId, meerkat_mob::AgentIdentity)>,
) -> Vec<meerkat_contracts::MobReportingMember> {
    reporting
        .into_iter()
        .map(|(mob_id, member)| meerkat_contracts::MobReportingMember {
            mob_id: mob_id.to_string(),
            agent_identity: member.to_string(),
        })
        .collect()
}

fn parse_mob_id(raw: &str) -> Result<meerkat_mob::MobId, McpToolError> {
    if raw.trim().is_empty() {
        return Err(McpToolError::invalid_params("mob_id must not be empty"));
    }
    Ok(meerkat_mob::MobId::from(raw))
}

fn parse_run_id(raw: &str) -> Result<meerkat_mob::RunId, McpToolError> {
    raw.parse::<meerkat_mob::RunId>()
        .map_err(|err| McpToolError::invalid_params(format!("invalid run_id: {err}")))
}

fn bind_prompt_param(params: Value, prompt: Option<String>) -> Result<Value, McpToolError> {
    let mut params = match params {
        Value::Null => serde_json::Map::new(),
        Value::Object(map) => map,
        _ => return Err(McpToolError::invalid_params("params must be an object")),
    };
    if let Some(prompt) = prompt
        && !params.contains_key("prompt")
    {
        params.insert("prompt".to_string(), Value::String(prompt));
    }
    Ok(Value::Object(params))
}

fn content_input_from_wire(
    input: WireContentInput,
) -> Result<meerkat_core::types::ContentInput, McpToolError> {
    meerkat_core::types::ContentInput::try_from(input).map_err(McpToolError::invalid_params)
}

fn wire_peer_target_from_wire(peer: MeerkatMobWirePeerTarget) -> meerkat_mob::PeerTarget {
    match peer {
        MeerkatMobWirePeerTarget::Local(member_id) => {
            meerkat_mob::PeerTarget::Local(member_id.into())
        }
        MeerkatMobWirePeerTarget::ExternalBinding(spec) => {
            meerkat_mob::PeerTarget::ExternalBinding(meerkat_mob::ExternalPeerBindingSpec::new(
                spec.name,
                spec.address,
                spec.identity,
            ))
        }
    }
}

fn unwire_peer_target_from_wire(
    peer: MeerkatMobUnwirePeerTarget,
) -> Result<meerkat_mob::PeerTarget, McpToolError> {
    match peer {
        MeerkatMobUnwirePeerTarget::Local(member_id) => {
            Ok(meerkat_mob::PeerTarget::Local(member_id.into()))
        }
        MeerkatMobUnwirePeerTarget::External(spec) => {
            let peer_name = meerkat_core::comms::PeerName::new(spec.name)
                .map_err(McpToolError::invalid_params)?;
            Ok(meerkat_mob::PeerTarget::ExternalName(peer_name))
        }
    }
}

fn runtime_mode_from_wire(mode: WireMobRuntimeMode) -> meerkat_mob::MobRuntimeMode {
    match mode {
        WireMobRuntimeMode::AutonomousHost => meerkat_mob::MobRuntimeMode::AutonomousHost,
        WireMobRuntimeMode::TurnDriven => meerkat_mob::MobRuntimeMode::TurnDriven,
    }
}

fn backend_kind_from_wire(kind: WireMobBackendKind) -> meerkat_mob::MobBackendKind {
    match kind {
        WireMobBackendKind::Session => meerkat_mob::MobBackendKind::Session,
        WireMobBackendKind::External => meerkat_mob::MobBackendKind::External,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_spawn_spec(
    profile: String,
    agent_identity: String,
    initial_message: Option<WireContentInput>,
    runtime_mode: Option<WireMobRuntimeMode>,
    backend: Option<WireMobBackendKind>,
    binding: Option<WireRuntimeBinding>,
    labels: Option<BTreeMap<String, String>>,
    context: Option<Value>,
    additional_instructions: Option<Vec<String>>,
    auth_binding: Option<WireAuthBindingRef>,
    placement: Option<String>,
    kickoff_notices: Option<WireMobKickoffNotices>,
) -> Result<meerkat_mob::SpawnMemberSpec, McpToolError> {
    // Caller labels and context pass the shared public metadata rule before
    // anything else of the spec is read, as on the JSON-RPC spawn methods: a
    // key Meerkat reserves for its own runtime facts is invalid params.
    meerkat::surface::validate_public_surface_metadata(labels.as_ref(), context.as_ref())
        .map_err(McpToolError::invalid_params)?;
    let mut spec = meerkat_mob::SpawnMemberSpec::new(profile.as_str(), agent_identity.as_str())
        .with_creation_source(meerkat_mob::MemberCreationSourceWitness::unavailable());
    spec.initial_message = initial_message.map(content_input_from_wire).transpose()?;
    spec.runtime_mode = runtime_mode.map(runtime_mode_from_wire);
    // Resolve binding: explicit binding takes precedence over legacy backend tag.
    // Conflicting backend + binding is rejected.
    spec.binding = match (binding, backend) {
        (Some(wb), None) => Some(runtime_binding_from_wire(wb)?),
        (Some(wb), Some(bk)) => {
            let resolved = runtime_binding_from_wire(wb)?;
            // Placement (`HostMaterialized`) is spawn vocabulary, not backend
            // vocabulary — it conflicts with any legacy `backend` tag.
            let backend_matches = match backend_kind_from_wire(bk) {
                meerkat_mob::MobBackendKind::Session => {
                    matches!(resolved, meerkat_mob::RuntimeBinding::Session)
                }
                meerkat_mob::MobBackendKind::External => {
                    matches!(resolved, meerkat_mob::RuntimeBinding::External { .. })
                }
            };
            if !backend_matches {
                return Err(McpToolError::invalid_params(
                    "conflicting 'backend' and 'binding' fields",
                ));
            }
            Some(resolved)
        }
        (None, Some(bk)) => {
            let kind = backend_kind_from_wire(bk);
            match kind {
                meerkat_mob::MobBackendKind::Session => Some(meerkat_mob::RuntimeBinding::Session),
                meerkat_mob::MobBackendKind::External => {
                    // Bare external without binding — let the actor reject it
                    // with a clear error about requiring RuntimeBinding.
                    spec.backend = Some(kind);
                    None
                }
            }
        }
        (None, None) => None,
    };
    spec.labels = labels;
    spec.context = context;
    spec.additional_instructions = additional_instructions;
    spec.auth_binding = auth_binding.map(Into::into);
    // ADJ-7 passthrough: placement admissibility (bound host, portability,
    // capability) is decided by the spawn-exec ladder's typed denial causes.
    spec.placement = placement.map(meerkat_mob::machines::mob_machine::HostId::from);
    if let Some(kickoff_notices) = kickoff_notices {
        spec.kickoff_notices = kickoff_notices_from_wire(kickoff_notices);
    }
    Ok(spec)
}

fn kickoff_notices_from_wire(notices: WireMobKickoffNotices) -> meerkat_mob::KickoffNotices {
    match notices {
        WireMobKickoffNotices::WiredPeers => meerkat_mob::KickoffNotices::WiredPeers,
        WireMobKickoffNotices::Off => meerkat_mob::KickoffNotices::Off,
    }
}

fn runtime_binding_from_wire(
    wb: WireRuntimeBinding,
) -> Result<meerkat_mob::RuntimeBinding, McpToolError> {
    match wb {
        WireRuntimeBinding::Session => Ok(meerkat_mob::RuntimeBinding::Session),
        WireRuntimeBinding::External {
            address,
            bootstrap_token,
            identity,
        } => {
            let resolved = identity
                .resolve()
                .map_err(|err| McpToolError::invalid_params(err.to_string()))?;
            Ok(meerkat_mob::RuntimeBinding::External {
                peer_id: resolved.peer_id.to_string(),
                address,
                bootstrap_token,
                pubkey: resolved.pubkey,
            })
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::MobMcpState;
    use std::collections::BTreeSet;

    /// ADJ-7: the public spawn surface threads `placement` through to the
    /// domain spec verbatim (comms peer id → `HostId`); absent placement
    /// stays `None`. Admission is NOT decided here — the spawn-exec ladder
    /// owns the typed placement denial causes.
    #[test]
    fn build_spawn_spec_threads_placement_to_the_domain_spec() {
        let placed = build_spawn_spec(
            "worker".to_string(),
            "b2".to_string(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some("host-peer-1".to_string()),
            None,
        )
        .expect("placed spawn spec builds");
        assert_eq!(
            placed.placement,
            Some(meerkat_mob::machines::mob_machine::HostId::from(
                "host-peer-1".to_string()
            )),
            "placement passes through to the domain spec"
        );

        let unplaced = build_spawn_spec(
            "worker".to_string(),
            "b2".to_string(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("unplaced spawn spec builds");
        assert_eq!(
            unplaced.placement, None,
            "absent placement stays None (controlling-host default)"
        );
    }

    /// The public spawn tools lower `kickoff_notices` to the domain spec as
    /// stated; an absent argument leaves the default, which tells the
    /// member's wired peers.
    #[test]
    fn build_spawn_spec_threads_kickoff_notices_to_the_domain_spec() {
        let build = |stated: Option<WireMobKickoffNotices>| {
            build_spawn_spec(
                "worker".to_string(),
                "b2".to_string(),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                stated,
            )
            .expect("the spawn spec builds")
            .kickoff_notices
        };
        assert_eq!(build(None), meerkat_mob::KickoffNotices::WiredPeers);
        assert_eq!(
            build(Some(WireMobKickoffNotices::WiredPeers)),
            meerkat_mob::KickoffNotices::WiredPeers
        );
        assert_eq!(
            build(Some(WireMobKickoffNotices::Off)),
            meerkat_mob::KickoffNotices::Off
        );
    }

    /// `kickoff_notices` is an argument of both public spawn tools: each
    /// takes its two values, refuses any other as invalid params that name
    /// it, and lists the property in the schema it advertises.
    #[tokio::test]
    async fn public_spawn_tools_take_kickoff_notices() {
        let state = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "public-kickoff-notices",
                    "profiles": {
                        "worker": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("create the mob");

        let spawn = |identity: &str, stated: &str| {
            json!({
                "mob_id": "public-kickoff-notices",
                "profile": "worker",
                "agent_identity": identity,
                "runtime_mode": "turn_driven",
                "kickoff_notices": stated,
            })
        };
        for (identity, stated) in [("w-default", "wired_peers"), ("w-off", "off")] {
            let spawned =
                handle_public_tools_call(&state, "meerkat_mob_spawn", &spawn(identity, stated))
                    .await;
            assert!(
                spawned.is_ok(),
                "meerkat_mob_spawn takes kickoff_notices {stated:?}: {spawned:?}"
            );
        }
        let batch = handle_public_tools_call(
            &state,
            "meerkat_mob_spawn_many",
            &json!({
                "mob_id": "public-kickoff-notices",
                "specs": [
                    {
                        "profile": "worker",
                        "agent_identity": "w-batch-off",
                        "runtime_mode": "turn_driven",
                        "kickoff_notices": "off"
                    },
                    {
                        "profile": "worker",
                        "agent_identity": "w-batch-default",
                        "runtime_mode": "turn_driven",
                        "kickoff_notices": "wired_peers"
                    }
                ]
            }),
        )
        .await
        .unwrap_or_else(|refused| {
            panic!("meerkat_mob_spawn_many takes kickoff_notices on a spec: {refused:?}")
        });
        let statuses: Vec<&str> = batch["results"]
            .as_array()
            .expect("results array")
            .iter()
            .map(|row| row["status"].as_str().unwrap_or("no status"))
            .collect();
        assert_eq!(statuses, ["spawned", "spawned"], "{batch}");

        let refused =
            handle_public_tools_call(&state, "meerkat_mob_spawn", &spawn("w-other", "sometimes"))
                .await
                .expect_err("a value outside the two is refused");
        assert_eq!(refused.code, -32602, "{refused:?}");
        assert!(
            refused.message.contains("unknown variant `sometimes`"),
            "the refusal names the value: {refused:?}"
        );

        for tool in ["meerkat_mob_spawn", "meerkat_mob_spawn_many"] {
            let schema = public_tools_list()
                .into_iter()
                .find(|entry| entry["name"] == tool)
                .and_then(|entry| entry.get("inputSchema").cloned())
                .unwrap_or_else(|| panic!("{tool} is advertised with a schema"))
                .to_string();
            assert!(
                schema.contains("\"kickoff_notices\"")
                    && schema.contains("\"wired_peers\"")
                    && schema.contains("\"off\""),
                "{tool} advertises kickoff_notices and its two values: {schema}"
            );
        }
    }

    /// All three public-tool surfaces must agree on the exact same name set:
    ///   (a) the [`PUBLIC_TOOLS`] source-of-truth table (via [`public_tool_names`]),
    ///   (b) the advertised catalog names from [`public_tools_list`],
    ///   (c) the dispatch arm names pinned in [`DISPATCH_TOOL_NAMES`].
    /// Adding or removing any roster entry or match arm without updating the
    /// others fails this test. `meerkat_mob_wait_ready` must be in all three.
    #[test]
    fn public_tool_surfaces_have_no_drift() {
        let table_names: BTreeSet<String> = public_tool_names()
            .into_iter()
            .map(str::to_string)
            .collect();

        let advertised_names: BTreeSet<String> = public_tools_list()
            .iter()
            .map(|tool| {
                tool["name"]
                    .as_str()
                    .expect("advertised tool entry must carry a string name")
                    .to_string()
            })
            .collect();

        let dispatch_names: BTreeSet<String> = DISPATCH_TOOL_NAMES
            .iter()
            .map(|name| name.to_string())
            .collect();

        assert_eq!(
            table_names, advertised_names,
            "roster/advertised name drift between PUBLIC_TOOLS and public_tools_list()"
        );
        assert_eq!(
            table_names, dispatch_names,
            "roster/dispatch name drift between PUBLIC_TOOLS and DISPATCH_TOOL_NAMES"
        );

        assert!(
            table_names.contains("meerkat_mob_wait_ready"),
            "meerkat_mob_wait_ready must be routable, advertised, and dispatched"
        );
        assert!(
            table_names.contains("meerkat_mob_run_result"),
            "meerkat_mob_run_result must be routable, advertised, and dispatched"
        );
        assert!(
            table_names.contains("meerkat_mob_run"),
            "meerkat_mob_run must be routable, advertised, and dispatched"
        );
        // Phase 7 (SD-4): the three multi-host OBSERVATION tools.
        for name in [
            "meerkat_mob_member_history",
            "meerkat_mob_hosts",
            "meerkat_mob_route_installs",
        ] {
            assert!(
                table_names.contains(name),
                "{name} must be routable, advertised, and dispatched"
            );
        }
        assert!(
            table_names.contains("meerkat_mob_release_member"),
            "meerkat_mob_release_member must be routable, advertised, and dispatched"
        );
        assert_eq!(
            table_names.len(),
            37,
            "expected exactly 37 public tools across all surfaces"
        );
    }

    /// T-B7 (SD-4 + §16.9 negatives, ADJ-P7-6): host/grant admin and live
    /// tool names — and the route-install drive — are DELIBERATELY absent
    /// from the roster and dispatch as unknown (fail-closed asymmetry).
    #[tokio::test]
    async fn host_grant_live_tool_names_stay_fail_closed() {
        let table_names: BTreeSet<String> = public_tool_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        let state = MobMcpState::new_in_memory();
        for name in [
            "meerkat_mob_bind_host",
            "meerkat_mob_revoke_host",
            "meerkat_mob_grant_scopes",
            "meerkat_mob_revoke_scopes",
            "meerkat_mob_grants",
            "meerkat_mob_member_live_open",
            "meerkat_mob_member_live_close",
            "meerkat_mob_member_live_status",
            "meerkat_mob_member_live_control",
            "meerkat_mob_drive_route_installs",
        ] {
            assert!(
                !table_names.contains(name),
                "{name} must NOT be advertised on the MCP surface"
            );
            let err = handle_public_tools_call(&state, name, &json!({"mob_id": "m"}))
                .await
                .expect_err("absent admin/live tool names must dispatch as unknown");
            assert_eq!(
                err.code, -32601,
                "{name} must fail closed as method-not-found"
            );
        }
    }

    /// A call whose arguments use a key that begins with
    /// `$serde_json::private::` is refused where it enters this surface,
    /// whatever the tool and wherever the key stands (a flow's activation
    /// parameters are one place where such a value would be kept): the
    /// answer is the invalid-params error, names the namespace and holds
    /// nothing of the arguments. Arguments that only resemble such a key
    /// are taken as before.
    #[tokio::test]
    async fn a_public_call_whose_arguments_use_a_reserved_key_is_refused_where_it_enters() {
        let state = MobMcpState::new_in_memory();
        for (case, arguments) in [
            (
                "the key behind another key in a flow's parameters",
                json!({
                    "mob_id": "private-notes",
                    "flow_id": "review",
                    "params": { "item": 1, "$serde_json::private::RawValue": "{}" }
                }),
            ),
            (
                "the key alone",
                json!({
                    "mob_id": "private-notes",
                    "params": { "$serde_json::private::RawValue": "{}" }
                }),
            ),
            (
                "another key of the namespace inside an array",
                json!({ "mob_id": "private-notes", "list": [1, { "$serde_json::private::Other": 2 }] }),
            ),
            (
                "the bare namespace as a key",
                json!({ "$serde_json::private::": "private-notes" }),
            ),
        ] {
            for name in [
                "meerkat_mob_flow_run",
                "meerkat_mob_list",
                "a_tool_this_surface_does_not_have",
            ] {
                let error = match handle_public_tools_call(&state, name, &arguments).await {
                    Err(error) => error,
                    Ok(answer) => panic!("{case}, {name}: the call is refused, not run: {answer}"),
                };
                assert_eq!(error.code, -32602, "{case}, {name}: {}", error.message);
                assert!(
                    error
                        .message
                        .contains("a key that begins with `$serde_json::private::`"),
                    "{case}, {name}: the answer names the reserved namespace: {}",
                    error.message
                );
                assert!(
                    !error.message.contains("private-notes") && !error.message.contains("RawValue"),
                    "{case}, {name}: the answer holds nothing of the arguments: {}",
                    error.message
                );
            }
        }

        handle_public_tools_call(
            &state,
            "meerkat_mob_list",
            &json!({
                "$serde_json": 1,
                "$serde_json::private": 2,
                "$SERDE_JSON::PRIVATE::RawValue": 3,
                "text": "$serde_json::private::RawValue"
            }),
        )
        .await
        .expect("arguments that only resemble such a key are taken");
    }

    /// A call whose arguments nest arrays and objects deeper than a value
    /// is kept is refused where it enters this surface, whatever the tool:
    /// the answer is the invalid-params error and names the bound.
    /// Arguments nested to the bound are taken as before.
    #[tokio::test]
    async fn a_public_call_whose_arguments_nest_past_the_bound_is_refused_where_it_enters() {
        /// The deepest nesting of arrays and objects that is taken.
        const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

        /// Arguments whose arrays and objects nest `depth` deep: the
        /// arguments' object, a flow's parameters, and arrays in them.
        fn arguments_nested(depth: usize) -> serde_json::Value {
            let mut value = json!(1);
            for _ in 2..depth {
                value = serde_json::Value::Array(vec![value]);
            }
            json!({ "params": { "rows": value } })
        }

        let state = MobMcpState::new_in_memory();
        for name in [
            "meerkat_mob_flow_run",
            "meerkat_mob_list",
            "a_tool_this_surface_does_not_have",
        ] {
            let arguments = arguments_nested(NESTING_BOUND + 1);
            let error = match handle_public_tools_call(&state, name, &arguments).await {
                Err(error) => error,
                Ok(answer) => panic!("{name}: the call is refused, not run: {answer}"),
            };
            assert_eq!(error.code, -32602, "{name}: {}", error.message);
            assert!(
                error.message.contains(&format!(
                    "arrays and objects nested more than {NESTING_BOUND} deep"
                )),
                "{name}: the answer names the bound: {}",
                error.message
            );
        }

        handle_public_tools_call(&state, "meerkat_mob_list", &arguments_nested(NESTING_BOUND))
            .await
            .expect("arguments nested to the bound are taken");
    }

    /// W4 laundering ratchet: after the §17.4 sweep, every remaining
    /// string-laundering `invalid_params` site in this file is a payload
    /// serialize (`serde_json::to_value`) or boundary identity-resolve
    /// site — zero mob-family errors are string-laundered. Adding a new
    /// laundering site bumps this count and must justify itself here.
    #[test]
    fn no_mob_family_error_laundering_remains() {
        let source = include_str!("public_mcp.rs");
        // Split so this test's own source never matches the needle.
        let needle = ["invalid_params(err", ".to_string())"].concat();
        let count = source.matches(needle.as_str()).count();
        // 7 serde_json::to_value payload-encode sites (flow_status,
        // run_result, profile create/get-some/get-none/list/update) + 1
        // WireTrustedPeerIdentity resolve in runtime_binding_from_wire.
        assert_eq!(
            count, 8,
            "unexpected string-laundering site count — a mob-family error is \
             being string-laundered instead of routed through \
             McpToolError::from_mob/from_mob_respawn/from_mob_destroy"
        );
    }

    /// T-B6: a ScopeDenied driven through `handle_public_tools_call` on a
    /// named-principal console renders TYPED — stable JSON-RPC code with
    /// the bare `{required, presented}` data — not a laundered -32602
    /// string.
    #[tokio::test]
    async fn public_dispatch_renders_mob_errors_typed_not_laundered() {
        // Owner console creates the mob; the named-principal console
        // shares the live handle (the ADJ-P5-10 deterministic lane).
        let owner = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &owner,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "typed-error-dispatch",
                    "profiles": {
                        "worker": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("owner creates mob");

        let viewer = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
            meerkat_core::auth::PrincipalId::new("viewer").expect("principal id"),
        ));
        let mob_id = meerkat_mob::MobId::from("typed-error-dispatch");
        let handle = owner
            .handle_for(&mob_id)
            .await
            .expect("owner handle for seeded mob");
        viewer.mob_insert_handle(mob_id, handle).await;

        // wait_kickoff enters the actor-linearized SubscribeEvents admission;
        // the ungranted viewer is denied with the typed pair.
        let err = handle_public_tools_call(
            &viewer,
            "meerkat_mob_wait_kickoff",
            &json!({"mob_id": "typed-error-dispatch"}),
        )
        .await
        .expect_err("ungranted principal must be scope-denied");

        assert_eq!(
            err.code,
            meerkat_contracts::ErrorCode::ScopeDenied.jsonrpc_code(),
            "ScopeDenied must carry the stable -32025 code, not -32602"
        );
        let data = err.data.expect("typed denial data");
        assert_eq!(
            data,
            json!({ "required": "subscribe_events", "presented": [] }),
            "data is the bare typed {{required, presented}} pair"
        );
    }

    /// `meerkat_mob_release_member` reaches the shared mob state under the
    /// retire scope: the owner's call answers the member it was asked for,
    /// and a principal without the scope is denied with the typed pair.
    #[tokio::test]
    async fn public_release_member_reaches_the_state_under_the_retire_scope() {
        let owner = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &owner,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "public-release-member",
                    "profiles": {
                        "worker": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("owner creates mob");
        handle_public_tools_call(
            &owner,
            "meerkat_mob_spawn",
            &json!({
                "mob_id": "public-release-member",
                "profile": "worker",
                "agent_identity": "w-a",
                "runtime_mode": "turn_driven"
            }),
        )
        .await
        .expect("spawn local member");

        let member = json!({"mob_id": "public-release-member", "agent_identity": "w-a"});
        // A member that seated nobody leaves nobody refused.
        let answer = json!({
            "mob_id": "public-release-member",
            "agent_identity": "w-a",
            // This host keeps no durable sessions: the member stays live.
            "release": "nothing_to_release",
            "reporting_members": [],
            "mob_kept": false
        });
        // A member right after its spawn is refused retryably until its
        // runtime binding has landed.
        let released = tokio::time::timeout(std::time::Duration::from_mins(1), async {
            loop {
                let call =
                    handle_public_tools_call(&owner, "meerkat_mob_release_member", &member).await;
                if let Ok(released) = call {
                    return released;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the idle member's release is admitted");
        let mut released = released;
        let session = released
            .as_object_mut()
            .and_then(|released| released.remove("session_id"));
        assert!(
            session.as_ref().is_some_and(serde_json::Value::is_string),
            "the release answers the session of the member it released: {session:?}"
        );
        assert_eq!(
            released, answer,
            "the release answers the member it was asked for"
        );

        // The tool reads the expectation: a session that is not the member's
        // releases nobody, and the member's own session is not stale.
        let mut expecting = member.clone();
        expecting["expected_session_id"] = json!(meerkat_core::SessionId::new().to_string());
        let stale = handle_public_tools_call(&owner, "meerkat_mob_release_member", &expecting)
            .await
            .expect("a stale expectation is answered, not refused");
        assert_eq!(
            stale,
            json!({
                "mob_id": "public-release-member",
                "agent_identity": "w-a",
                "release": "stale",
                "reporting_members": [],
                "mob_kept": false
            }),
            "a session that is not the member's releases nobody and names no session"
        );
        expecting["expected_session_id"] = session.clone().expect("the member's session");
        let matching = handle_public_tools_call(&owner, "meerkat_mob_release_member", &expecting)
            .await
            .expect("the member's own session is answered");
        assert_eq!(matching["release"], "nothing_to_release");
        assert_eq!(Some(&matching["session_id"]), session.as_ref());

        let viewer = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
            meerkat_core::auth::PrincipalId::new("viewer").expect("principal id"),
        ));
        let mob_id = meerkat_mob::MobId::from("public-release-member");
        let handle = owner
            .handle_for(&mob_id)
            .await
            .expect("owner handle for seeded mob");
        viewer.mob_insert_handle(mob_id, handle).await;
        let err = handle_public_tools_call(&viewer, "meerkat_mob_release_member", &member)
            .await
            .expect_err("a principal without the retire scope is denied");
        assert_eq!(
            err.code,
            meerkat_contracts::ErrorCode::ScopeDenied.jsonrpc_code()
        );
        assert_eq!(
            err.data,
            Some(json!({ "required": "retire", "presented": [] })),
            "the release asks the retire scope"
        );
    }

    #[tokio::test]
    async fn public_mob_list_owner_gate_renders_typed_scope_denial() {
        let viewer = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
            meerkat_core::auth::PrincipalId::new("viewer").expect("principal id"),
        ));

        let err = handle_public_tools_call(&viewer, "meerkat_mob_list", &json!({}))
            .await
            .expect_err("cross-mob enumeration is owner-only");

        assert_eq!(
            err.code,
            meerkat_contracts::ErrorCode::ScopeDenied.jsonrpc_code()
        );
        assert_eq!(
            err.data,
            Some(json!({ "required": "list", "presented": [] }))
        );
    }

    /// Gate for remediation rows #32/#157: every public mob MCP tool's
    /// `inputSchema` must be produced by `schema_for!` via [`typed_schema`],
    /// never a hand-authored `json!` literal. `schema_for!` always stamps the
    /// root with a `$schema` meta-schema URL; hand-written `json!({...})` object
    /// literals in this surface never carry one. Asserting `$schema` is present
    /// on every advertised schema therefore fails on the old hand-literal form
    /// and passes once each entry routes through `typed_schema::<T>()`.
    #[test]
    fn public_tool_schemas_are_typed_not_handwritten() {
        for entry in PUBLIC_TOOLS {
            let schema = (entry.schema)();
            assert!(
                schema.get("$schema").and_then(Value::as_str).is_some(),
                "tool {} has a hand-authored json! schema (missing $schema marker); \
                 it must derive from schema_for! via typed_schema::<T>()",
                entry.name
            );
        }
    }

    const ED25519_PUBLIC_KEY_7: &str = "ed25519:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
    const ED25519_PUBLIC_KEY_ZERO: &str = "ed25519:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    fn canonical_external_peer_target() -> MeerkatMobWirePeerTarget {
        serde_json::from_value(serde_json::json!({
            "external_binding": {
                "name": "external-worker",
                "address": "inproc://external-worker",
                "identity": {
                    "kind": "ed25519_public_key",
                    "public_key": ED25519_PUBLIC_KEY_7
                }
            }
        }))
        .expect("canonical external peer target should deserialize")
    }

    fn external_runtime_binding(public_key: &str) -> meerkat_contracts::WireRuntimeBinding {
        serde_json::from_value(serde_json::json!({
            "kind": "external",
            "address": "inproc://external-worker",
            "identity": {
                "kind": "ed25519_public_key",
                "public_key": public_key
            }
        }))
        .expect("canonical external runtime binding should deserialize")
    }

    #[test]
    fn public_mcp_wire_accepts_typed_external_binding_request() {
        let target = wire_peer_target_from_wire(canonical_external_peer_target());

        let meerkat_mob::PeerTarget::ExternalBinding(binding) = target else {
            panic!("canonical external peer should remain a mob-resolved external binding");
        };
        assert_eq!(binding.name, "external-worker");
        assert_eq!(binding.address, "inproc://external-worker");
    }

    #[test]
    fn public_mcp_wire_rejects_external_peer_raw_peer_id_shape() {
        let err = serde_json::from_value::<MeerkatMobWirePeerTarget>(serde_json::json!({
            "external": {
                "name": "external-worker",
                "peer_id": meerkat_core::comms::PeerId::from_ed25519_pubkey(&[7u8; 32]).to_string(),
                "address": "inproc://external-worker",
                "pubkey": vec![7u8; 32]
            }
        }))
        .expect_err("raw peer_id/pubkey external peer shape must be rejected");

        let msg = err.to_string();
        assert!(
            msg.contains("external") || msg.contains("external_binding"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn public_mcp_wire_rejects_external_peer_missing_pubkey_material() {
        let err = serde_json::from_value::<MeerkatMobWirePeerTarget>(serde_json::json!({
            "external_binding": {
                "name": "external-worker",
                "address": "inproc://external-worker",
                "identity": {
                    "kind": "ed25519_public_key"
                }
            }
        }))
        .expect_err("external peer identity must not default missing pubkey material");

        let msg = err.to_string();
        assert!(
            msg.contains("public_key") || msg.contains("identity"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn public_mcp_unwire_accepts_external_peer_name_handle() {
        let target = unwire_peer_target_from_wire(
            serde_json::from_value::<MeerkatMobUnwirePeerTarget>(serde_json::json!({
                "external": { "name": "external-worker" }
            }))
            .expect("external handle should deserialize"),
        )
        .expect("external handle should convert");

        let meerkat_mob::PeerTarget::ExternalName(peer_name) = target else {
            panic!("unwire external should use the external peer handle");
        };
        assert_eq!(peer_name.as_str(), "external-worker");
    }

    #[test]
    fn public_mcp_wire_schema_uses_external_binding_without_raw_peer_atoms() {
        let tools = public_tools_list();
        let schema = tools
            .iter()
            .find(|tool| tool["name"] == "meerkat_mob_wire")
            .and_then(|tool| tool.get("inputSchema"))
            .expect("wire schema present");
        let schema_text = serde_json::to_string(schema).expect("schema should encode");

        assert!(schema_text.contains("external_binding"));
        assert!(
            !schema_text.contains("\"peer_id\"") && !schema_text.contains("\"pubkey\""),
            "wire schema must not expose raw comms identity atoms: {schema_text}"
        );
    }

    #[test]
    fn public_mcp_wire_members_batch_schema_is_member_identity_edges_only() {
        let tools = public_tools_list();
        let schema = tools
            .iter()
            .find(|tool| tool["name"] == "meerkat_mob_wire_members_batch")
            .and_then(|tool| tool.get("inputSchema"))
            .expect("wire_members_batch schema present");
        let schema_text = serde_json::to_string(schema).expect("schema should encode");

        assert!(schema_text.contains("mob_id"));
        assert!(schema_text.contains("edges"));
        assert!(schema_text.contains("\"a\""));
        assert!(schema_text.contains("\"b\""));
        assert!(
            !schema_text.contains("external")
                && !schema_text.contains("\"peer\"")
                && !schema_text.contains("\"peer_id\"")
                && !schema_text.contains("\"pubkey\""),
            "batch schema must stay local-member only: {schema_text}"
        );
    }

    #[test]
    fn public_mcp_spawn_binding_resolves_canonical_external_identity() {
        let binding = runtime_binding_from_wire(external_runtime_binding(ED25519_PUBLIC_KEY_7))
            .expect("canonical runtime binding identity should resolve");

        let meerkat_mob::RuntimeBinding::External {
            peer_id,
            address,
            pubkey,
            ..
        } = binding
        else {
            panic!("expected external runtime binding");
        };
        let expected_pubkey = [7u8; 32];
        assert_eq!(address, "inproc://external-worker");
        assert_eq!(
            peer_id,
            meerkat_core::comms::PeerId::from_ed25519_pubkey(&expected_pubkey).to_string()
        );
        assert_eq!(pubkey, expected_pubkey);
    }

    #[test]
    fn public_mcp_spawn_binding_rejects_raw_peer_id_shape() {
        let err =
            serde_json::from_value::<meerkat_contracts::WireRuntimeBinding>(serde_json::json!({
                "kind": "external",
                "peer_id": meerkat_core::comms::PeerId::from_ed25519_pubkey(&[7u8; 32]).to_string(),
                "address": "inproc://external-worker",
                "pubkey": vec![7u8; 32]
            }))
            .expect_err("raw peer_id/pubkey external runtime binding shape must be rejected");

        let msg = err.to_string();
        assert!(
            msg.contains("peer_id") || msg.contains("identity"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn public_mcp_spawn_binding_rejects_zero_pubkey() {
        let err = runtime_binding_from_wire(external_runtime_binding(ED25519_PUBLIC_KEY_ZERO))
            .expect_err("zero pubkey external runtime binding must be rejected");

        assert!(
            err.message.contains("public_key") || err.message.contains("non-zero"),
            "expected pubkey validation error, got: {}",
            err.message
        );
    }

    #[allow(dead_code)]
    async fn spawn_realtime_open_info_stub(
        open_info: Value,
    ) -> (
        String,
        tokio::sync::oneshot::Receiver<Value>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind realtime rpc stub");
        let addr = listener
            .local_addr()
            .expect("realtime rpc stub local addr")
            .to_string();
        let (captured_tx, captured_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept realtime rpc stub");
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = tokio::io::BufReader::new(read_half).lines();
            let mut captured_tx = Some(captured_tx);
            while let Some(line) = reader
                .next_line()
                .await
                .expect("read realtime rpc stub line")
            {
                let value: Value =
                    serde_json::from_str(&line).expect("parse realtime rpc stub request");
                let id = value["id"].clone();
                let method = value["method"]
                    .as_str()
                    .expect("realtime rpc stub request method");
                let response = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "server": "realtime-stub",
                        }
                    }),
                    "realtime/open_info" => {
                        if let Some(tx) = captured_tx.take() {
                            let _ = tx.send(value["params"].clone());
                        }
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": open_info,
                        })
                    }
                    other => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32601,
                            "message": format!("unexpected method: {other}"),
                        }
                    }),
                };
                write_half
                    .write_all(response.to_string().as_bytes())
                    .await
                    .expect("write realtime rpc stub response");
                write_half
                    .write_all(b"\n")
                    .await
                    .expect("terminate realtime rpc stub response");
                write_half
                    .flush()
                    .await
                    .expect("flush realtime rpc stub response");
                if method == "realtime/open_info" {
                    break;
                }
            }
        });
        (addr, captured_rx, task)
    }

    #[allow(dead_code)]
    fn live_test_definition(mob_id: &str) -> meerkat_mob::MobDefinition {
        let mut profiles = std::collections::BTreeMap::new();
        profiles.insert(
            meerkat_mob::ProfileName::from("worker"),
            meerkat_mob::ProfileBinding::Inline(Box::new(meerkat_mob::profile::Profile {
                model_fallback: None,
                model: "claude-sonnet-4-5".to_string(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: Vec::new(),
                tools: meerkat_mob::profile::ToolConfig {
                    comms: true,
                    ..meerkat_mob::profile::ToolConfig::default()
                },
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: meerkat_mob::MobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        let mut definition = meerkat_mob::MobDefinition::explicit(meerkat_mob::MobId::from(mob_id));
        definition.profiles = profiles;
        definition
    }

    #[tokio::test]
    async fn public_tools_reject_raw_dispatcher_tool_names() {
        let state = MobMcpState::new_in_memory();
        let err = handle_public_tools_call(&state, "mob_create", &json!({}))
            .await
            .expect_err("raw mob_create must stay unavailable on public MCP surface");
        assert_eq!(err.code, -32601);
    }

    #[tokio::test]
    async fn public_tools_create_mob_and_reject_internal_fields() {
        let state = MobMcpState::new_in_memory();

        let created = handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "typed-public-mob",
                    "profiles": {
                        "lead": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("typed public create");
        assert_eq!(created["mob_id"], "typed-public-mob");

        let err = handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "bad-mob",
                    "profiles": {
                        "lead": {
                            "model": "gpt-5.4",
                            "tools": {
                                "comms": true,
                                "rust_bundles": ["internal-only"]
                            }
                        }
                    }
                }
            }),
        )
        .await
        .expect_err("internal profile tool bundles must be rejected");
        assert_eq!(err.code, -32602);

        let names: Vec<_> = public_tools_list()
            .into_iter()
            .filter_map(|tool| tool.get("name").and_then(Value::as_str).map(str::to_string))
            .collect();
        assert!(names.contains(&"meerkat_mob_create".to_string()));
        assert!(!names.contains(&"mob_create".to_string()));
    }

    /// The public `meerkat_mob_create` makes no ordinary mob under an id of
    /// the form temporary councils own: invalid params, as for any invalid
    /// definition, naming the reserved identifier.
    #[tokio::test]
    async fn public_mob_create_refuses_an_id_of_the_council_form() {
        let state = MobMcpState::new_in_memory();
        let err = handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "council--from-a-client",
                    "profiles": {
                        "lead": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect_err("an ordinary mob under the council form must be refused");
        assert_eq!(err.code, -32602);
        assert!(
            err.message.contains("reserved_system_identifier")
                && err.message.contains("council--from-a-client"),
            "the refusal names the reserved id: {}",
            err.message
        );
        assert!(
            state
                .handle_for(&meerkat_mob::MobId::from("council--from-a-client"))
                .await
                .is_err(),
            "no mob is created"
        );
    }

    /// The public `meerkat_mob_create` takes a definition and nothing else:
    /// a key that claims a temporary council or a convener, beside the
    /// definition or inside it, is refused as invalid parameters before the
    /// host's create hook is asked, and the create it does make is no
    /// council's.
    #[tokio::test]
    async fn public_mob_create_refuses_a_claimed_council_or_convener() {
        let state = MobMcpState::new_in_memory();
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = Arc::clone(&asked);
        state
            .set_before_create(Arc::new(move |request: crate::MobCreateRequest| {
                recorder
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(request);
                Box::pin(async { Ok(()) })
            }))
            .expect("bind the create hook");
        let definition = |id: &str| {
            json!({
                "id": id,
                "profiles": {
                    "worker": {
                        "model": "gpt-5.4",
                        "tools": {"comms": true}
                    }
                }
            })
        };
        let claim = json!({
            "council_id": "claimed-council",
            "convener_session_id": meerkat_core::SessionId::new(),
        });

        for key in ["council", "convener", "convener_session_id"] {
            let mut beside = json!({ "definition": definition("claims-beside") });
            beside[key] = claim.clone();
            let err = handle_public_tools_call(&state, "meerkat_mob_create", &beside)
                .await
                .expect_err("a key beside the definition is refused");
            assert_eq!(err.code, -32602, "{key} beside the definition");

            let mut inside = definition("claims-inside");
            inside[key] = claim.clone();
            let err = handle_public_tools_call(
                &state,
                "meerkat_mob_create",
                &json!({ "definition": inside }),
            )
            .await
            .expect_err("a key inside the definition is refused");
            assert_eq!(err.code, -32602, "{key} inside the definition");
        }
        assert!(
            asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "a refused request never reaches the create hook"
        );

        let created = handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({ "definition": definition("public-create") }),
        )
        .await
        .expect("typed public create");
        assert_eq!(created["mob_id"], "public-create");
        assert_eq!(
            *asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![crate::MobCreateRequest {
                mob_id: meerkat_mob::MobId::from("public-create"),
                owner_bridge_session_id: None,
                implicit_delegation_mob: false,
                council: None,
            }]
        );
    }

    #[tokio::test]
    async fn public_mcp_lifecycle_rejects_unknown_action_at_contract_boundary() {
        let state = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "typed-public-lifecycle-rejects-unknown",
                    "profiles": {
                        "lead": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("create typed public mob");

        let err = handle_public_tools_call(
            &state,
            "meerkat_mob_lifecycle",
            &json!({
                "mob_id": "typed-public-lifecycle-rejects-unknown",
                "action": "explode"
            }),
        )
        .await
        .expect_err("unknown action must fail at contract parse boundary");

        assert_eq!(err.code, -32602);
        assert!(
            err.message.contains("unknown variant")
                && !err.message.contains("unknown lifecycle action"),
            "unexpected error: {}",
            err.message
        );

        let status = handle_public_tools_call(
            &state,
            "meerkat_mob_status",
            &json!({"mob_id": "typed-public-lifecycle-rejects-unknown"}),
        )
        .await
        .expect("status after rejected lifecycle action");
        assert_eq!(status["status"], "Running");

        handle_public_tools_call(
            &state,
            "meerkat_mob_lifecycle",
            &json!({
                "mob_id": "typed-public-lifecycle-rejects-unknown",
                "action": "destroy"
            }),
        )
        .await
        .expect("cleanup mob");
    }

    #[tokio::test]
    async fn public_mcp_lifecycle_accepts_typed_contract_params() {
        let state = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "typed-public-lifecycle-complete",
                    "profiles": {
                        "lead": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("create typed public mob");

        let params = meerkat_contracts::MobLifecycleParams {
            mob_id: "typed-public-lifecycle-complete".to_string(),
            action: meerkat_contracts::WireMobLifecycleAction::Complete,
        };
        let payload = serde_json::to_value(&params).expect("typed lifecycle params serialize");
        let result = handle_public_tools_call(&state, "meerkat_mob_lifecycle", &payload)
            .await
            .expect("typed lifecycle action dispatches");
        let result: meerkat_contracts::MobLifecycleResult =
            serde_json::from_value(result).expect("typed lifecycle result");

        assert_eq!(result.mob_id, "typed-public-lifecycle-complete");
        assert_eq!(
            result.action,
            meerkat_contracts::WireMobLifecycleAction::Complete
        );
        assert!(result.ok);

        handle_public_tools_call(
            &state,
            "meerkat_mob_lifecycle",
            &json!({
                "mob_id": "typed-public-lifecycle-complete",
                "action": "destroy"
            }),
        )
        .await
        .expect("cleanup mob");
    }

    #[tokio::test]
    async fn public_tools_spawn_many_returns_typed_failure_cause() {
        let state = MobMcpState::new_in_memory();

        let created = handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "typed-public-spawn-many",
                    "profiles": {
                        "worker": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("typed public create");

        let spawned = handle_public_tools_call(
            &state,
            "meerkat_mob_spawn_many",
            &json!({
                "mob_id": created["mob_id"],
                "specs": [{
                    "profile": "missing",
                    "agent_identity": "w-missing"
                }]
            }),
        )
        .await
        .expect("spawn_many returns per-member failure row");
        let row = &spawned["results"].as_array().expect("results array")[0];
        assert_eq!(row["status"], "failed");
        assert_eq!(row["result"]["cause"], "profile_not_found");
        assert!(
            row["result"]["message"].as_str().is_some_and(|msg| {
                msg.contains("profile not found") && msg.contains("missing")
            })
        );
        assert!(row.get("ok").is_none());
        assert!(row.get("error").is_none());
    }

    #[tokio::test]
    async fn public_mcp_wire_members_batch_returns_batch_report_shape() {
        let state = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "typed-public-wire-members-batch",
                    "profiles": {
                        "worker": {
                            "model": "gpt-5.4",
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("create typed public mob");

        for agent_identity in ["w-a", "w-b"] {
            handle_public_tools_call(
                &state,
                "meerkat_mob_spawn",
                &json!({
                    "mob_id": "typed-public-wire-members-batch",
                    "profile": "worker",
                    "agent_identity": agent_identity,
                    "runtime_mode": "turn_driven"
                }),
            )
            .await
            .expect("spawn local member");
        }

        let result = handle_public_tools_call(
            &state,
            "meerkat_mob_wire_members_batch",
            &json!({
                "mob_id": "typed-public-wire-members-batch",
                "edges": [{"a": "w-a", "b": "w-b"}]
            }),
        )
        .await
        .expect("batch wires local members");

        assert_eq!(result["requested"], 1);
        assert_eq!(result["wired"], json!([{ "a": "w-a", "b": "w-b" }]));
        assert_eq!(
            result["already_wired"]
                .as_array()
                .expect("already_wired array")
                .len(),
            0
        );

        let second = handle_public_tools_call(
            &state,
            "meerkat_mob_wire_members_batch",
            &json!({
                "mob_id": "typed-public-wire-members-batch",
                "edges": [{"a": "w-b", "b": "w-a"}]
            }),
        )
        .await
        .expect("batch reports already-wired local edge");

        assert_eq!(second["requested"], 1);
        assert_eq!(second["wired"].as_array().expect("wired array").len(), 0);
        assert_eq!(second["already_wired"], json!([{ "a": "w-a", "b": "w-b" }]));
    }

    /// the public MCP member-send tool routes a caller key to the
    /// keyed door instead of dropping or refusing it at parse. A state with no
    /// bound continuation service answers the typed idempotency_unavailable,
    /// before any member lookup.
    #[tokio::test]
    async fn mcp_member_send_tool_routes_the_key() {
        let state = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "keyed-mcp-mob",
                    "profiles": {
                        "lead": { "model": "gpt-5.4", "tools": {"comms": true} }
                    }
                }
            }),
        )
        .await
        .expect("typed public create");
        let err = handle_public_tools_call(
            &state,
            "meerkat_mob_member_send",
            &json!({
                "mob_id": "keyed-mcp-mob",
                "agent_identity": "worker-1",
                "content": "keyed",
                "idempotency_key": "item-1",
            }),
        )
        .await
        .expect_err("no continuation service is bound on an in-memory state");
        let data = err.data.clone().unwrap_or_default();
        assert_eq!(data["kind"], "idempotency_unavailable", "{err:?}");
    }

    /// An unkeyed send through the public MCP tool to a runtime-backed
    /// member answers the input the member's runtime admitted for it.
    #[tokio::test]
    async fn mcp_member_send_tool_answers_the_admitted_input() {
        let state = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "admission-mcp-mob",
                    "profiles": {
                        "worker": {
                            "model": "gpt-5.4",
                            "external_addressable": true,
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("typed public create");
        handle_public_tools_call(
            &state,
            "meerkat_mob_spawn",
            &json!({
                "mob_id": "admission-mcp-mob",
                "profile": "worker",
                "agent_identity": "worker-1",
                "runtime_mode": "turn_driven"
            }),
        )
        .await
        .expect("spawn a runtime-backed member");
        let answer = handle_public_tools_call(
            &state,
            "meerkat_mob_member_send",
            &json!({
                "mob_id": "admission-mcp-mob",
                "agent_identity": "worker-1",
                "content": "unkeyed",
            }),
        )
        .await
        .expect("an unkeyed send is delivered");
        assert!(answer.get("continuation").is_none(), "{answer}");
        assert!(answer["admission"]["session_id"].is_string(), "{answer}");
        assert!(answer["admission"]["input_id"].is_string(), "{answer}");
    }

    /// A replayed external delivery answers the existing input; another key is another input.
    #[tokio::test]
    async fn a_replayed_external_delivery_answers_the_existing_input() {
        async fn deliver(
            state: &MobMcpState,
            identity: meerkat_mob::MobExternalDeliveryIdentity,
        ) -> Result<meerkat_mob::MemberDeliveryReceipt, meerkat_mob::MobError> {
            state
                .mob_member_send_with_external_identity(
                    &meerkat_mob::MobId::from("replayed-delivery-mob"),
                    meerkat_mob::AgentIdentity::from("worker-1"),
                    meerkat_core::types::ContentInput::from("the same words"),
                    meerkat_core::types::HandlingMode::Queue,
                    None,
                    identity,
                )
                .await
        }
        let state = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "replayed-delivery-mob",
                    "profiles": {
                        "worker": {
                            "model": "gpt-5.4",
                            "external_addressable": true,
                            "tools": {"comms": true}
                        }
                    }
                }
            }),
        )
        .await
        .expect("create");
        handle_public_tools_call(
            &state,
            "meerkat_mob_spawn",
            &json!({
                "mob_id": "replayed-delivery-mob",
                "profile": "worker",
                "agent_identity": "worker-1",
                "runtime_mode": "turn_driven"
            }),
        )
        .await
        .expect("spawn");
        let key_one = meerkat_mob::MobExternalDeliveryIdentity::new(
            "delivery-key-1",
            uuid::Uuid::new_v4().to_string(),
        )
        .expect("identity one");
        let key_two = meerkat_mob::MobExternalDeliveryIdentity::new(
            "delivery-key-2",
            uuid::Uuid::new_v4().to_string(),
        )
        .expect("identity two");
        let first = deliver(&state, key_one.clone()).await;
        let replay = deliver(&state, key_one).await;
        let other = deliver(&state, key_two).await;
        let first = first
            .expect("first send")
            .admission
            .expect("first admission");
        let replay = replay
            .expect("replay answered")
            .admission
            .expect("replay admission");
        let other = other
            .expect("other send")
            .admission
            .expect("other admission");
        assert!(!first.deduplicated, "{first:?}");
        assert!(replay.deduplicated, "a replay is deduplicated: {replay:?}");
        assert_eq!(
            replay.input_id, first.input_id,
            "a replay names the existing input"
        );
        assert_eq!(replay.session_id, first.session_id);
        assert_ne!(
            other.input_id, first.input_id,
            "another key is another input"
        );
    }

    /// A native work authorization host that admits nothing: these rows only
    /// need one installed.
    struct RefuseAllWork;

    impl meerkat_runtime::input_authority::NativeWorkAuthorizationHost for RefuseAllWork {
        fn authenticate_association(
            &self,
            _runtime_id: &meerkat_runtime::LogicalRuntimeId,
            _input: &meerkat_runtime::input::Input,
            _ingress: &meerkat_runtime::input_authority::NativeIngressContext,
            _association: &meerkat_authorization_contracts::work_association::InputAuthorityAssociation,
        ) -> Result<(), meerkat_runtime::input_authority::NativeAdmissionError> {
            Err(
                meerkat_core::OperationRefused::new(meerkat_core::OperationRefusalKind::Denied)
                    .into(),
            )
        }

        fn work_context(
            &self,
            _batch: &meerkat_runtime::input_authority::NativeWorkBatch,
        ) -> Result<
            meerkat_core::authorization::WorkAuthorizationContext,
            meerkat_runtime::input_authority::NativeWorkContextError,
        > {
            Err(meerkat_runtime::input_authority::NativeWorkContextError::MalformedAcceptedWork)
        }
    }

    /// A keyed member send on a governed runtime is refused, typed, before
    /// anything commits: a continuation carries no native work binding it
    /// could be admitted under there.
    #[tokio::test]
    async fn mcp_member_send_key_on_a_governed_runtime_is_refused_before_commit() {
        let runtime = Arc::new(
            meerkat_runtime::MeerkatMachine::ephemeral()
                .with_native_work_authorization_host(Arc::new(RefuseAllWork))
                .expect("install the host"),
        );
        let state = MobMcpState::from_acquired_runtime_adapter(
            Arc::new(crate::LocalSessionService::new_over_runtime_for_tests(
                Arc::clone(&runtime),
            )),
            Some(runtime),
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .into_shared();
        let bindings = meerkat::ContinuationHostBindings::default();
        state
            .bind_continuations(
                meerkat_runtime::RuntimeDeliveryInbox::new(Arc::new(
                    meerkat_runtime::InMemoryRuntimeStore::new(),
                )),
                &bindings,
            )
            .expect("bind the state's continuations");
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": "keyed-governed-mob",
                    "profiles": {
                        "lead": { "model": "gpt-5.4", "tools": {"comms": true} }
                    }
                }
            }),
        )
        .await
        .expect("typed public create");
        let err = handle_public_tools_call(
            &state,
            "meerkat_mob_member_send",
            &json!({
                "mob_id": "keyed-governed-mob",
                "agent_identity": "worker-1",
                "content": "keyed",
                "idempotency_key": "item-18",
            }),
        )
        .await
        .expect_err("a governed runtime refuses a keyed send");
        let data = err.data.clone().unwrap_or_default();
        assert_eq!(data["kind"], "idempotency_unavailable", "{err:?}");
        assert_eq!(data["cause"], "governed_runtime", "{err:?}");
        let status = state
            .continuation_service()
            .expect("bound")
            .continuation_status(
                &meerkat::ContinuationOwner::Member {
                    mob_id: "keyed-governed-mob".to_string(),
                    identity: "worker-1".to_string(),
                },
                &meerkat::ContinuationKey::new(format!(
                    "{}item-18",
                    crate::MEMBER_SEND_CONTINUATION_KEY_PREFIX
                ))
                .expect("key"),
            )
            .await
            .expect("status");
        assert_eq!(
            status,
            meerkat::ContinuationStatus::NotCommitted,
            "nothing was committed"
        );
    }

    // Caller labels and context on the two public spawn tools. Core reserves
    // the mob discovery label keys and the `meerkat.` namespace for facts the
    // runtime owns (`meerkat_core::surface_metadata`); the tools answer a
    // reserved key as the JSON-RPC `mob/spawn` and `mob/spawn_many` methods
    // do: invalid params with the rule's own message, and nothing spawned.

    /// A fresh in-memory state with one mob of a `worker` profile. Mob ids
    /// are unique per call: a test may open several, and the in-process
    /// routes of a mob id outlive its state.
    async fn spawn_metadata_mob() -> (Arc<MobMcpState>, String) {
        static NEXT_MOB: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let mob_id = format!(
            "public-spawn-metadata-{}",
            NEXT_MOB.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let state = MobMcpState::new_in_memory();
        handle_public_tools_call(
            &state,
            "meerkat_mob_create",
            &json!({
                "definition": {
                    "id": mob_id,
                    "profiles": {
                        "worker": { "model": "gpt-5.4", "tools": {"comms": true} }
                    }
                }
            }),
        )
        .await
        .expect("create the mob");
        (state, mob_id)
    }

    /// One line per seated member with the labels of its roster row, then
    /// one line per `member_spawned` event with its labels.
    async fn seated_label_sets(state: &Arc<MobMcpState>, mob_id: &str) -> Vec<String> {
        let mob_id = meerkat_mob::MobId::from(mob_id);
        let mut lines = Vec::new();
        for member in state
            .mob_list_members(&mob_id)
            .await
            .expect("list the mob's members")
        {
            lines.push(format!(
                "member '{}' of profile '{}': roster labels {:?}",
                member.agent_identity, member.role, member.labels
            ));
        }
        for event in state
            .mob_events(&mob_id, 0, 1000)
            .await
            .expect("read the mob's events")
        {
            if let meerkat_mob::MobEventKind::MemberSpawned(spawned) = event.kind {
                lines.push(format!(
                    "member_spawned event of '{}': labels {:?}",
                    spawned.agent_identity, spawned.labels
                ));
            }
        }
        lines
    }

    fn spawn_metadata_with_key(key: &str) -> Value {
        let mut metadata = serde_json::Map::new();
        metadata.insert("org".to_string(), json!("acme"));
        metadata.insert(key.to_string(), json!("caller-value"));
        Value::Object(metadata)
    }

    /// Arguments of `meerkat_mob_spawn` (`"one"`) or of
    /// `meerkat_mob_spawn_many` (`"many"`: an entry with no labels and no
    /// context first, then the entry that carries them).
    fn spawn_metadata_arguments(shape: &str, mob_id: &str, labels: Value, context: Value) -> Value {
        match shape {
            "one" => json!({
                "mob_id": mob_id,
                "profile": "worker",
                "agent_identity": "w-labelled",
                "runtime_mode": "turn_driven",
                "labels": labels,
                "context": context,
            }),
            _ => json!({
                "mob_id": mob_id,
                "specs": [
                    {
                        "profile": "worker",
                        "agent_identity": "w-plain",
                        "runtime_mode": "turn_driven",
                    },
                    {
                        "profile": "worker",
                        "agent_identity": "w-labelled",
                        "runtime_mode": "turn_driven",
                        "labels": labels,
                        "context": context,
                    },
                ],
            }),
        }
    }

    fn spawn_tool_of(shape: &str) -> &'static str {
        match shape {
            "one" => "meerkat_mob_spawn",
            _ => "meerkat_mob_spawn_many",
        }
    }

    /// The call is refused as invalid params with exactly `message`, and the
    /// mob seats nobody (for a batch: none of its entries).
    async fn assert_spawn_metadata_refused(
        shape: &str,
        labels: Value,
        context: Value,
        message: String,
    ) {
        let tool = spawn_tool_of(shape);
        let (state, mob_id) = spawn_metadata_mob().await;
        let outcome = handle_public_tools_call(
            &state,
            tool,
            &spawn_metadata_arguments(shape, &mob_id, labels, context),
        )
        .await;
        let seated = seated_label_sets(&state, &mob_id).await;
        match outcome {
            Err(err) => {
                assert_eq!(err.code, -32602, "{tool} answers invalid params: {err:?}");
                assert_eq!(err.message, message, "{tool}: {err:?}");
            }
            Ok(payload) => panic!(
                "{tool} accepted the call and answered {payload}; the mob holds:\n{}",
                seated.join("\n")
            ),
        }
        assert!(
            seated.is_empty(),
            "a refused {tool} seats no member; the mob holds:\n{}",
            seated.join("\n")
        );
    }

    async fn assert_spawn_label_key_refused(shape: &str, key: &str) {
        assert_spawn_metadata_refused(
            shape,
            spawn_metadata_with_key(key),
            Value::Null,
            format!("metadata label key '{key}' is reserved for Meerkat-owned runtime facts"),
        )
        .await;
    }

    async fn assert_spawn_context_key_refused(shape: &str, key: &str) {
        assert_spawn_metadata_refused(
            shape,
            Value::Null,
            spawn_metadata_with_key(key),
            format!("app_context key '{key}' is reserved for Meerkat-owned runtime facts"),
        )
        .await;
    }

    #[tokio::test]
    async fn public_spawn_refuses_the_label_key_mob_id() {
        assert_spawn_label_key_refused("one", "mob_id").await;
    }

    #[tokio::test]
    async fn public_spawn_refuses_the_label_key_role() {
        assert_spawn_label_key_refused("one", "role").await;
    }

    #[tokio::test]
    async fn public_spawn_refuses_the_label_key_meerkat_id() {
        assert_spawn_label_key_refused("one", "meerkat_id").await;
    }

    #[tokio::test]
    async fn public_spawn_refuses_the_label_key_agent_identity() {
        assert_spawn_label_key_refused("one", "agent_identity").await;
    }

    #[tokio::test]
    async fn public_spawn_refuses_a_label_key_of_the_meerkat_namespace() {
        assert_spawn_label_key_refused("one", "meerkat.runtime_id").await;
    }

    #[tokio::test]
    async fn public_spawn_refuses_a_context_key_of_the_meerkat_namespace() {
        assert_spawn_context_key_refused("one", "meerkat.runtime_id").await;
    }

    #[tokio::test]
    async fn public_spawn_many_refuses_the_label_key_mob_id() {
        assert_spawn_label_key_refused("many", "mob_id").await;
    }

    #[tokio::test]
    async fn public_spawn_many_refuses_the_label_key_role() {
        assert_spawn_label_key_refused("many", "role").await;
    }

    #[tokio::test]
    async fn public_spawn_many_refuses_the_label_key_meerkat_id() {
        assert_spawn_label_key_refused("many", "meerkat_id").await;
    }

    #[tokio::test]
    async fn public_spawn_many_refuses_the_label_key_agent_identity() {
        assert_spawn_label_key_refused("many", "agent_identity").await;
    }

    #[tokio::test]
    async fn public_spawn_many_refuses_a_label_key_of_the_meerkat_namespace() {
        assert_spawn_label_key_refused("many", "meerkat.runtime_id").await;
    }

    #[tokio::test]
    async fn public_spawn_many_refuses_a_context_key_of_the_meerkat_namespace() {
        assert_spawn_context_key_refused("many", "meerkat.runtime_id").await;
    }

    /// Core's rule reads label keys without regard to letter case: a key that
    /// differs from a reserved name only in case is refused too, on each tool.
    #[tokio::test]
    async fn public_spawn_refuses_a_label_key_that_differs_only_in_letter_case() {
        assert_spawn_label_key_refused("one", "Role").await;
        assert_spawn_label_key_refused("one", "MOB_ID").await;
    }

    #[tokio::test]
    async fn public_spawn_many_refuses_a_label_key_that_differs_only_in_letter_case() {
        assert_spawn_label_key_refused("many", "Role").await;
        assert_spawn_label_key_refused("many", "MOB_ID").await;
    }

    /// The tools answer with the message of the rule the JSON-RPC spawn
    /// methods call, in the forms that rule covers beyond the plain keys: a
    /// key in another letter case and the bare namespace token, as a label
    /// key and (the namespace forms) as a top-level context key.
    #[tokio::test]
    async fn public_spawn_tools_answer_the_shared_metadata_rule() {
        for shape in ["one", "many"] {
            for key in [
                "Role",
                "Mob_Id",
                "MEERKAT_ID",
                "Agent_Identity",
                "MEERKAT.runtime_id",
                "meerkat",
            ] {
                let labels = BTreeMap::from([(key.to_string(), "caller-value".to_string())]);
                let rule = meerkat::surface::validate_public_surface_metadata(Some(&labels), None)
                    .expect_err("the shared rule refuses the label key");
                assert_spawn_metadata_refused(shape, json!(labels), Value::Null, rule).await;
            }
            for key in ["MEERKAT.runtime_id", "meerkat"] {
                let context = Value::Object(serde_json::Map::from_iter([(
                    key.to_string(),
                    json!("caller-value"),
                )]));
                let rule = meerkat::surface::validate_public_surface_metadata(None, Some(&context))
                    .expect_err("the shared rule refuses the context key");
                assert_spawn_metadata_refused(shape, Value::Null, context, rule).await;
            }
        }
    }

    /// Ordinary labels and context are taken as before: the member is seated
    /// and its roster row and `member_spawned` event carry the caller's
    /// labels. The mob discovery names are reserved as label keys only, so a
    /// context may use them as top-level keys, as on the JSON-RPC methods.
    #[tokio::test]
    async fn public_spawn_tools_keep_ordinary_labels_and_context() {
        let labels = json!({"org": "acme", "tier": "gold"});
        let context = json!({"client_ref": {"view": "compact"}, "role": "reviewer"});
        for shape in ["one", "many"] {
            let tool = spawn_tool_of(shape);
            let (state, mob_id) = spawn_metadata_mob().await;
            handle_public_tools_call(
                &state,
                tool,
                &spawn_metadata_arguments(shape, &mob_id, labels.clone(), context.clone()),
            )
            .await
            .unwrap_or_else(|err| panic!("{tool} takes ordinary labels and context: {err:?}"));

            let members = state
                .mob_list_members(&meerkat_mob::MobId::from(mob_id.as_str()))
                .await
                .expect("list the mob's members");
            let labelled = members
                .iter()
                .find(|member| member.agent_identity.as_str() == "w-labelled")
                .unwrap_or_else(|| panic!("{tool} seats the labelled member"));
            let expected = BTreeMap::from([
                ("org".to_string(), "acme".to_string()),
                ("tier".to_string(), "gold".to_string()),
            ]);
            assert_eq!(labelled.labels, expected, "{tool}: roster labels");
            let seated = seated_label_sets(&state, &mob_id).await;
            assert!(
                seated.iter().any(|line| {
                    line == &format!("member_spawned event of 'w-labelled': labels {expected:?}")
                }),
                "{tool}: the spawn event carries the labels; the mob holds:\n{}",
                seated.join("\n")
            );
            assert_eq!(
                members.len(),
                if shape == "one" { 1 } else { 2 },
                "{tool}: every entry is seated"
            );
        }
    }
}
