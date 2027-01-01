//! Gateway protocol bridges: delegate identity-first provider operations to
//! Python/TypeScript SDKs via JSON-RPC callbacks over the stdio bridge.
//!
//! Each bridge implements the corresponding provider trait from `contracts.rs` and
//! delegates to the SDK by sending a JSON-RPC request through `StdioCallbackBridge`
//! and deserializing the response.
//!
//! Wire format conventions (REQ-34 through REQ-39):
//! - AgentIdentity: string
//! - FencingToken / CheckpointVersion / ContinuityGeneration: integer
//! - LeaseGrant.ttl: integer milliseconds
//! - SessionSnapshot.data: base64 string
//! - All operations use request/response JSON-RPC (no notification-only failure paths)
//! - Errors propagate as JSON-RPC errors → typed Rust errors

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use meerkat_core::agent::AgentToolDispatcher;
use meerkat_core::types::ToolCallView;
use meerkat_core::{ContentBlock, ToolDef, ToolResult, error::ToolError, ops::ToolDispatchOutcome};
use serde_json::{Value, json};

use super::contracts::{
    AgentCustomizer, ContinuityStore, LeaseProvider, RosterProvider, TopologyProvider,
};
use super::types::{
    AgentBuildContext, AgentBuildDraft, AgentIdentity, AgentRuntimeServices, CheckpointVersion,
    ContinuityGeneration, ContinuityRecord, ContinuityResolveState, ContinuityStoreError,
    CustomizerError, DurableAgentSpec, FencingToken, LeaseAcquireResult, LeaseError, LeaseGrant,
    LeaseRenewResult, LocalExternalToolOverlay, ManagedPeerEdge, RosterContext, RosterError,
    SessionSnapshot, TopologyContext, TopologyError,
};
use crate::mob_handle_runtime::SessionCreatedContext;

// ---------------------------------------------------------------------------
// CallbackBridge trait — abstracts the stdio callback mechanism for testability
// ---------------------------------------------------------------------------

/// Trait abstracting the JSON-RPC callback mechanism.
///
/// In production this is `StdioCallbackBridge` from `rpc_gateway.rs`.
/// In tests this can be replaced with a mock.
#[async_trait]
pub trait CallbackBridge: Send + Sync {
    /// Send a JSON-RPC request and wait for the response.
    async fn call(&self, method: &str, params: Value) -> Result<Value, String>;
}

// ---------------------------------------------------------------------------
// REQ-35: Gateway ContinuityStore bridge
// ---------------------------------------------------------------------------

/// Gateway-side `ContinuityStore` that delegates to Python/TypeScript via JSON-RPC.
///
/// `as_incremental_sessions` returns `None`, stated explicitly (the trait has
/// no default): the callback wire protocol carries only whole-snapshot verbs
/// (`continuity/save_snapshot` and friends), so SDK-hosted stores cannot
/// advertise the cursor-carrying session-delta capability
/// ([`ContinuityIncrementalSessions`](super::contracts::ContinuityIncrementalSessions))
/// without new callback methods. Identity-first launches persisting through
/// this store therefore stay on the loudly-reported whole-blob path (H2) —
/// unlike the bundled `LocalContinuityStore`, which ships the channel.
pub struct GatewayContinuityStore {
    bridge: Box<dyn CallbackBridge>,
}

impl GatewayContinuityStore {
    pub fn new(bridge: impl CallbackBridge + 'static) -> Self {
        Self {
            bridge: Box::new(bridge),
        }
    }
}

#[async_trait]
impl ContinuityStore for GatewayContinuityStore {
    // The SDK callback protocol has no retained-history/coverage contract.
    // Refuse extension activation explicitly, before any member can execute.
    #[cfg(feature = "extension-state")]
    async fn enable_identity_binding_history(&self) -> Result<(), ContinuityStoreError> {
        Err(ContinuityStoreError::UnsupportedAuthority {
            capability: "SDK-hosted identity binding history",
        })
    }

    async fn resolve_many(
        &self,
        identities: &[AgentIdentity],
    ) -> Result<BTreeMap<AgentIdentity, ContinuityResolveState>, ContinuityStoreError> {
        let id_strings: Vec<&str> = identities.iter().map(AgentIdentity::as_str).collect();
        let params = json!({ "identities": id_strings });
        let result = self
            .bridge
            .call("callback/continuity_store/resolve_many", params)
            .await
            .map_err(ContinuityStoreError::Io)?;

        let map: BTreeMap<AgentIdentity, ContinuityResolveState> =
            serde_json::from_value(result)
                .map_err(|e| ContinuityStoreError::Io(format!("deserialize resolve_many: {e}")))?;
        Ok(map)
    }

    /// Forward the by-session record lookup instead of inheriting the
    /// trait's `Ok(None)` default.
    ///
    /// The default is a negative that READS AS FACT: "this session has no
    /// bound record" is indistinguishable from "this store cannot answer".
    /// Both owner-authority passes - the pre-prepare publication and the
    /// post-prepare registration - treat absence as ordinary and skip, which
    /// is right for a never-persisted identity and catastrophic for a store
    /// that simply was not asked. Inheriting the default therefore made owner
    /// pre-registration silently INERT for every SDK-hosted continuity store,
    /// so those hosts could not clear the prepare-time durable-tail refusal at
    /// all. Two hosts were in that class before this landed.
    ///
    /// A host that does not implement the callback now surfaces a transport
    /// error, which both callers log, rather than a silent false negative.
    async fn resolve_record_by_session(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<Option<(ContinuityRecord, FencingToken, CheckpointVersion)>, ContinuityStoreError>
    {
        let params = json!({ "session_id": session_id.to_string() });
        let result = self
            .bridge
            .call(
                "callback/continuity_store/resolve_record_by_session",
                params,
            )
            .await
            .map_err(ContinuityStoreError::Io)?;
        if result.is_null() {
            return Ok(None);
        }
        // Named fields rather than a positional triple: an SDK implementor
        // should not have to know the tuple order to answer correctly.
        #[derive(serde::Deserialize)]
        struct BoundRecord {
            record: ContinuityRecord,
            fencing_token: u64,
            checkpoint_version: u64,
        }
        let bound: BoundRecord = serde_json::from_value(result).map_err(|e| {
            ContinuityStoreError::Io(format!("deserialize resolve_record_by_session: {e}"))
        })?;
        Ok(Some((
            bound.record,
            FencingToken::new(bound.fencing_token),
            CheckpointVersion::new(bound.checkpoint_version),
        )))
    }

    async fn session_owner(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<Option<AgentIdentity>, ContinuityStoreError> {
        let result = self
            .bridge
            .call(
                "callback/continuity_store/session_owner",
                json!({ "session_id": session_id.to_string() }),
            )
            .await
            .map_err(ContinuityStoreError::Io)?;
        serde_json::from_value(result)
            .map_err(|e| ContinuityStoreError::Io(format!("deserialize session owner: {e}")))
    }

    async fn load_session_snapshot(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<Option<SessionSnapshot>, ContinuityStoreError> {
        let params = json!({ "session_id": session_id.to_string() });
        let result = self
            .bridge
            .call("callback/continuity_store/load_session_snapshot", params)
            .await
            .map_err(ContinuityStoreError::Io)?;

        if result.is_null() {
            return Ok(None);
        }

        let snapshot: SessionSnapshot = serde_json::from_value(result)
            .map_err(|e| ContinuityStoreError::Io(format!("deserialize snapshot: {e}")))?;
        Ok(Some(snapshot))
    }

    async fn delete_session_snapshot_if_current_revision(
        &self,
        session_id: &meerkat_core::types::SessionId,
        expected_current_revision: &str,
    ) -> Result<bool, ContinuityStoreError> {
        let params = json!({
            "session_id": session_id.to_string(),
            "expected_current_revision": expected_current_revision,
        });
        let result = self
            .bridge
            .call(
                "callback/continuity_store/delete_session_snapshot_if_current_revision",
                params,
            )
            .await;

        match result {
            Ok(value) => serde_json::from_value(value).map_err(|e| {
                ContinuityStoreError::Io(format!(
                    "deserialize delete_session_snapshot_if_current_revision: {e}"
                ))
            }),
            Err(e)
                if e.contains("unknown continuity_store operation")
                    || e.contains("method not found")
                    || e.contains("not implemented") =>
            {
                Ok(false)
            }
            Err(e) => Err(parse_continuity_store_error(&e)),
        }
    }

    async fn save_session_snapshot(
        &self,
        identity: &AgentIdentity,
        session_id: &meerkat_core::types::SessionId,
        generation: ContinuityGeneration,
        version: CheckpointVersion,
        fencing_token: FencingToken,
        snapshot: &SessionSnapshot,
    ) -> Result<(), ContinuityStoreError> {
        let params = json!({
            "identity": identity.as_str(),
            "session_id": session_id.to_string(),
            "generation": generation.get(),
            "version": version.get(),
            "fencing_token": fencing_token.get(),
            "snapshot": serde_json::to_value(snapshot)
                .map_err(|e| ContinuityStoreError::Io(format!("serialize snapshot: {e}")))?,
        });
        let result = self
            .bridge
            .call("callback/continuity_store/save_session_snapshot", params)
            .await;

        match result {
            Ok(_) => Ok(()),
            Err(e) => Err(parse_continuity_store_error(&e)),
        }
    }

    async fn upsert_continuity_record(
        &self,
        record: &super::types::ContinuityRecord,
        fencing_token: FencingToken,
    ) -> Result<(), ContinuityStoreError> {
        let params = json!({
            "record": serde_json::to_value(record)
                .map_err(|e| ContinuityStoreError::Io(format!("serialize record: {e}")))?,
            "fencing_token": fencing_token.get(),
        });
        let result = self
            .bridge
            .call("callback/continuity_store/upsert_continuity_record", params)
            .await;

        match result {
            Ok(_) => Ok(()),
            Err(e) => Err(parse_continuity_store_error(&e)),
        }
    }

    async fn delete_continuity_record(
        &self,
        identity: &AgentIdentity,
        fencing_token: FencingToken,
    ) -> Result<(), ContinuityStoreError> {
        let params = json!({
            "identity": identity.as_str(),
            "fencing_token": fencing_token.get(),
        });
        let result = self
            .bridge
            .call("callback/continuity_store/delete_continuity_record", params)
            .await;

        match result {
            Ok(_) => Ok(()),
            Err(e) => Err(parse_continuity_store_error(&e)),
        }
    }
    /// `None`, stated: the callback wire protocol carries only whole-snapshot
    /// verbs (`continuity/save_snapshot` and friends), so an SDK-hosted store
    /// cannot serve the cursor-carrying session-delta channel without new
    /// callback methods. Launches persisting through it stay on the loudly
    /// reported whole-blob path.
    fn as_incremental_sessions(
        &self,
    ) -> Option<std::sync::Arc<dyn crate::identity_first::contracts::ContinuityIncrementalSessions>>
    {
        None
    }
}

/// Parse a callback error string into a typed `ContinuityStoreError`.
///
/// The SDK-side provider is expected to include structured error info in the
/// error message. We do best-effort parsing here.
fn parse_continuity_store_error(err: &str) -> ContinuityStoreError {
    if err.contains("stale_fencing_token") || err.contains("StaleFencingToken") {
        // The SDK should include structured error details; fall back to Io
        // if we can't parse them.
        ContinuityStoreError::Io(format!("stale fencing token: {err}"))
    } else if err.contains("stale_checkpoint_version") || err.contains("StaleCheckpointVersion") {
        ContinuityStoreError::Io(format!("stale checkpoint version: {err}"))
    } else if err.contains("not_found") || err.contains("NotFound") {
        ContinuityStoreError::Io(format!("not found: {err}"))
    } else if err.contains("corruption") || err.contains("Corruption") {
        ContinuityStoreError::Corruption(err.to_string())
    } else {
        ContinuityStoreError::Io(err.to_string())
    }
}

// ---------------------------------------------------------------------------
// REQ-36: Gateway LeaseProvider bridge
// ---------------------------------------------------------------------------

/// Gateway-side `LeaseProvider` that delegates to Python/TypeScript via JSON-RPC.
pub struct GatewayLeaseProvider {
    bridge: Box<dyn CallbackBridge>,
}

impl GatewayLeaseProvider {
    pub fn new(bridge: impl CallbackBridge + 'static) -> Self {
        Self {
            bridge: Box::new(bridge),
        }
    }
}

#[async_trait]
impl LeaseProvider for GatewayLeaseProvider {
    async fn acquire_leases(
        &self,
        identities: &[AgentIdentity],
        runtime_instance: &str,
    ) -> Result<BTreeMap<AgentIdentity, LeaseAcquireResult>, LeaseError> {
        let id_strings: Vec<&str> = identities.iter().map(AgentIdentity::as_str).collect();
        let params = json!({
            "identities": id_strings,
            "runtime_instance": runtime_instance,
        });
        let result = self
            .bridge
            .call("callback/lease_provider/acquire_leases", params)
            .await
            .map_err(LeaseError::Io)?;

        serde_json::from_value(result)
            .map_err(|e| LeaseError::Io(format!("deserialize acquire_leases: {e}")))
    }

    async fn renew_leases(
        &self,
        grants: &[LeaseGrant],
    ) -> Result<BTreeMap<AgentIdentity, LeaseRenewResult>, LeaseError> {
        let grants_json = serde_json::to_value(grants)
            .map_err(|e| LeaseError::Io(format!("serialize grants: {e}")))?;
        let params = json!({ "grants": grants_json });
        let result = self
            .bridge
            .call("callback/lease_provider/renew_leases", params)
            .await
            .map_err(LeaseError::Io)?;

        serde_json::from_value(result)
            .map_err(|e| LeaseError::Io(format!("deserialize renew_leases: {e}")))
    }

    async fn release_leases(&self, grants: &[LeaseGrant]) -> Result<(), LeaseError> {
        let grants_json = serde_json::to_value(grants)
            .map_err(|e| LeaseError::Io(format!("serialize grants: {e}")))?;
        let params = json!({ "grants": grants_json });
        self.bridge
            .call("callback/lease_provider/release_leases", params)
            .await
            .map_err(LeaseError::Io)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// REQ-37: Gateway RosterProvider bridge
// ---------------------------------------------------------------------------

/// Gateway-side `RosterProvider` that delegates to Python/TypeScript via JSON-RPC.
///
/// Wire shape of `callback/roster_provider/roster` params:
///
/// ```json
/// { "context": { "mob_definition": { ... } | null, "previous_identities": ["a:b", ...] } }
/// ```
///
/// The `RosterContext` is nested under `context`, the same envelope the
/// topology (`compute_edges`) and customizer (`customize_build`) callbacks
/// use and the one both SDK dispatchers read. Until 2026-09-04 the struct
/// was serialized as the whole params object, so the SDK-hosted callback
/// always saw `{}` and could not read either field.
pub struct GatewayRosterProvider {
    bridge: Box<dyn CallbackBridge>,
}

impl GatewayRosterProvider {
    pub fn new(bridge: impl CallbackBridge + 'static) -> Self {
        Self {
            bridge: Box::new(bridge),
        }
    }
}

#[async_trait]
impl RosterProvider for GatewayRosterProvider {
    async fn roster(&self, context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        let context = serde_json::to_value(context)
            .map_err(|e| RosterError::Io(format!("serialize roster context: {e}")))?;
        let params = json!({ "context": context });
        let result = self
            .bridge
            .call("callback/roster_provider/roster", params)
            .await
            .map_err(RosterError::Io)?;

        refuse_roster_rows_naming_tool_overrides(&result)?;
        serde_json::from_value(result)
            .map_err(|e| RosterError::Io(format!("deserialize roster: {e}")))
    }
}

/// Refuses the roster `rows`, as a host wrote it in JSON, when one of its
/// rows names tool overrides with any value but null. Every place that
/// reads roster rows from JSON asks this first: the gateway's roster
/// callback and a gateway's launch option.
///
/// A roster row carries no tool overrides in this release: the row type
/// has no such member, and reading the JSON into it would drop the member
/// without a word, so an agent its host meant to hold short of its profile
/// would be built on the whole profile. The roster is refused instead, and
/// nothing falls back to a stored spec.
///
/// # Errors
/// [`RosterError::Refused`], naming the first such row.
pub fn refuse_roster_rows_naming_tool_overrides(rows: &Value) -> Result<(), RosterError> {
    match roster_row_naming_tool_overrides(rows) {
        Some(identity) => Err(RosterError::Refused(format!(
            "roster row '{identity}' names `tool_overrides`: a host's roster row carries no \
             tool overrides in this release. Remove the member: tool overrides are set on an \
             agent created at run time, through `meta/identity/create` or \
             `meta/identity/update`"
        ))),
        None => Ok(()),
    }
}

/// The identity of the first row of the roster `rows`, as its host wrote it
/// in JSON, that names tool overrides with any value but null; `None` when
/// no row does. A row that names them without an identity answers an empty
/// name.
fn roster_row_naming_tool_overrides(rows: &Value) -> Option<String> {
    rows.as_array()?.iter().find_map(|row| {
        row.get(crate::rpc::identity_methods::TOOL_OVERRIDES_MEMBER)
            .filter(|overrides| !overrides.is_null())
            .map(|_| {
                row.get("identity")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            })
    })
}

// ---------------------------------------------------------------------------
// REQ-38: Gateway AgentCustomizer bridge
// ---------------------------------------------------------------------------

/// The process's one counter of customize scopes.
///
/// A scope id names one build to the SDK, which routes that build's
/// callback tools by the id alone, so that the SDK can register
/// external-tool handlers in `customize_build` (parity with the
/// `build_agent` scope). A fresh scope per call is correct:
/// `customize_build` runs again at each seat, fresh life and role
/// migration of the identity and for each build of its member (a
/// restarted member's first wake included, and a member the start builds
/// held once the roster pass composes it), and the host re-registers
/// under the new scope.
///
/// Every customizer bridge of the process draws from this counter,
/// however many bridges a host builds (one per mob) and wherever it
/// builds them: there is no second counter to construct and nothing for
/// a caller to hand on, so two bridges never mint the same scope id. It
/// starts at 1 in each process, so a scope id names a build only within
/// the process that minted it; nothing stores one. The id's form is
/// unchanged and opaque to the SDK.
static NEXT_CUSTOMIZE_SCOPE: AtomicU64 = AtomicU64::new(1);

/// The mob a member-building callback names.
struct CallbackMob {
    /// The text of the mob's id; never empty.
    id: String,
    /// The mob's incarnation, as its canonical text
    /// ([`meerkat_mob::MobHandle::incarnation`]): the same for every build
    /// of this mob, restarts included, and another for a mob created under
    /// this id after it.
    incarnation: String,
}

/// The mob a member-building callback names: the text of its id and of its
/// incarnation, both read from one handle.
///
/// It is the mob whose handle `services` hold: the mob of the identity
/// runtime that issued the build (`customize_build`) or that the bridge
/// serves (`after_create`, `compute_edges`). `Ok(None)` without a handle:
/// the callback then names no mob, and its `mob_id` is left out.
///
/// An id that is the empty text names no mob: no request can address it,
/// and an SDK reads an empty `mob_id` as a mob of its own. Sent, it would
/// file the member under a mob that does not exist; left out, under the
/// host's own mob. The callback is refused instead: `Err` carries the text
/// of its error, and the host is not asked.
fn callback_mob(services: &AgentRuntimeServices) -> Result<Option<CallbackMob>, String> {
    let Some(mob) = services.mob_handle() else {
        return Ok(None);
    };
    let id = mob.mob_id().to_string();
    if id.is_empty() {
        return Err(
            "the member's mob has an empty id: a callback cannot name it, so the host is not \
             asked"
                .to_string(),
        );
    }
    Ok(Some(CallbackMob {
        id,
        incarnation: mob.incarnation().to_string(),
    }))
}

/// The id of the mob a member-building callback names ([`callback_mob`]),
/// for the callbacks that name the mob alone.
fn callback_mob_id(services: &AgentRuntimeServices) -> Result<Option<String>, String> {
    Ok(callback_mob(services)?.map(|mob| mob.id))
}

/// Gateway-side `AgentCustomizer` that delegates to Python/TypeScript via JSON-RPC.
///
/// Wire shape of `callback/agent_customizer/customize_build` params:
///
/// ```json
/// { "scope_id": "customize-a:b-7", "mob_id": "my-mob", "mob_incarnation": "0f6c...", "context": { ... }, "spec": { ... }, "draft": { ... } }
/// ```
///
/// and of `callback/agent_customizer/after_create` params:
///
/// ```json
/// { "identity": "a:b", "session_id": "...", "mob_id": "my-mob", "model": "...", "labels": { ... }, "system_prompt": null }
/// ```
///
/// `mob_id` is the id of the mob the member belongs to. `customize_build`
/// reads it from the build's own context (the mob handle of its
/// `runtime_services`); `after_create`, whose context carries no services,
/// from the runtime services the bridge was given
/// ([`Self::with_runtime_services`]): one bridge serves one mob's identity
/// runtime. A gateway names its launch mob in every such callback. `mob_id`
/// is left out, never null and never empty, when there is no mob handle; a
/// mob whose id is the empty text is refused, and the host is not asked. It
/// sits beside the context, whose own members are unchanged. An SDK that
/// does not know it ignores it.
///
/// `mob_incarnation` is the incarnation of that mob, as text, in
/// `customize_build` alone (the callback whose scope an SDK keeps): present
/// exactly when `mob_id` is, read from the same handle. Every build of one
/// mob names the same incarnation, across restarts too; a mob created under
/// the id of a destroyed one names another, which is how an SDK learns that
/// the scopes it keeps under that mob id are of a mob that is gone. An SDK
/// that does not know the member ignores it.
pub struct GatewayAgentCustomizer {
    bridge: Arc<dyn CallbackBridge>,
    /// The bridge's own way to call a host tool, when it has one: it can
    /// tell the host that a call was cut. `None`: the tools go over
    /// [`CallbackBridge::call`], which carries requests only.
    host_tool_calls: Option<Arc<dyn crate::host_tool_call::HostToolCalls>>,
    /// The host's installed artifacts, from its trusted bootstrap. `None`:
    /// the host selected none, and callback tools stay unassociated.
    installed_artifacts: Option<Arc<crate::tool_artifacts::InstalledArtifacts>>,
    /// The runtime services of the identity runtime this bridge serves:
    /// their mob is the one `after_create` names. Empty: it names none.
    runtime_services: AgentRuntimeServices,
}

impl GatewayAgentCustomizer {
    pub fn new(bridge: impl CallbackBridge + 'static) -> Self {
        Self {
            bridge: Arc::new(bridge),
            host_tool_calls: None,
            installed_artifacts: None,
            runtime_services: AgentRuntimeServices::empty(),
        }
    }

    /// Call the tools this customizer's builds register through
    /// `host_tool_calls`, the bridge's own way to call a host tool: a call
    /// that is cut is then told to the host.
    #[must_use]
    pub(crate) fn with_host_tool_calls(
        mut self,
        host_tool_calls: Arc<dyn crate::host_tool_call::HostToolCalls>,
    ) -> Self {
        self.host_tool_calls = Some(host_tool_calls);
        self
    }

    /// Verify every callback tool's artifact reference against the host's
    /// installed artifacts; with a set, every callback tool must name one.
    #[must_use]
    pub fn with_installed_artifacts(
        mut self,
        installed_artifacts: Option<Arc<crate::tool_artifacts::InstalledArtifacts>>,
    ) -> Self {
        self.installed_artifacts = installed_artifacts;
        self
    }

    /// The runtime services of the identity runtime this bridge serves (the
    /// services that runtime was built with). `after_create` names their
    /// mob; without them it names none. `customize_build` does not read
    /// them: each build's context carries its own.
    #[must_use]
    pub fn with_runtime_services(mut self, runtime_services: AgentRuntimeServices) -> Self {
        self.runtime_services = runtime_services;
        self
    }

    /// This bridge for another identity runtime: the same callback bridge
    /// and the same installed artifacts, serving the runtime with
    /// `runtime_services`. Its `after_create` names the mob of those
    /// services; this bridge keeps naming its own.
    #[must_use]
    pub fn for_runtime_services(&self, runtime_services: AgentRuntimeServices) -> Self {
        Self {
            bridge: Arc::clone(&self.bridge),
            host_tool_calls: self.host_tool_calls.clone(),
            installed_artifacts: self.installed_artifacts.clone(),
            runtime_services,
        }
    }
}

/// Convert a `callback/call_tool` result envelope into model-facing content
/// blocks.
///
/// Rich content is **opt-in**. The SDK sends a `content_blocks` field (an array
/// of runtime `ContentBlock`s, e.g. `{"type":"image",...}`) ONLY when a handler
/// explicitly returned rich content via `tool_content(...)` / `ToolResultContent`.
/// When present and a valid, non-empty list, those blocks are used verbatim — so
/// a callback/bridge tool can hand the model an image (parity with native tools
/// like `generate_image`).
///
/// Otherwise the legacy `content` value becomes a single text block (a string
/// as-is, any other JSON compact-serialized). A plain handler return therefore
/// keeps its prior text behavior, and a tool that returns a JSON array of *data*
/// is never silently reinterpreted as content blocks.
pub fn callback_result_to_content(result: &Value) -> Vec<ContentBlock> {
    if let Some(blocks_val) = result.get("content_blocks") {
        match serde_json::from_value::<Vec<ContentBlock>>(blocks_val.clone()) {
            Ok(blocks) if !blocks.is_empty() => return blocks,
            _ => tracing::warn!(
                "callback/call_tool `content_blocks` was not a non-empty list of valid \
                 content blocks; falling back to text"
            ),
        }
    }
    let text = result
        .get("content")
        .map(|v| {
            v.as_str()
                .map(ToString::to_string)
                .unwrap_or_else(|| serde_json::to_string(v).unwrap_or_default())
        })
        .unwrap_or_else(|| serde_json::to_string(result).unwrap_or_default());
    vec![ContentBlock::Text { text }]
}

/// Provenance source of every SDK callback tool the gateway publishes, from
/// either `callback/build_agent` or `customize_build`.
///
/// A build's `scope_id` routes `callback/call_tool` to the handlers the SDK
/// registered for that build, so it stays per build. The source names the
/// SDK host itself: one id for every build of the gateway's one SDK host,
/// stable across restarts. A visibility witness recorded against one build,
/// such as a delegate helper's inherited ceiling or a host filter, therefore
/// matches the same host tool in any later build, while Meerkat still matches
/// it strictly by kind and source id.
pub(crate) const SDK_CALLBACK_SOURCE_ID: &str = "meta-callback:sdk-host";

/// How an SDK callback tool is offered to a member's model, as the SDK host
/// says with the optional `discovery` key of the tool's wire object, on
/// either callback path (`callback/build_agent` or `customize_build`).
///
/// It decides how the tool's definition reaches the model and nothing about
/// who may use the tool: the member's tool policy hides, refuses and filters
/// a deferred tool exactly as it does an inline one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CallbackToolDiscovery {
    /// The definition is sent with every request. The default, and what
    /// every callback tool was before the key existed.
    #[default]
    Inline,
    /// The tool may wait behind the member's deferred tool catalog: the
    /// model finds it with `tool_catalog_search`, asks for it with
    /// `tool_catalog_load`, and is sent its definition from then on.
    Deferred,
}

impl CallbackToolDiscovery {
    /// Read the `discovery` key of the wire object of the callback tool
    /// `tool`. No key and `null` are the default. A value that is neither
    /// `"inline"` nor `"deferred"` is an error that names the tool, never a
    /// silent default: a host that asked for something this gateway does not
    /// know is told so.
    pub(crate) fn of_wire_tool(
        tool: &str,
        object: &serde_json::Map<String, Value>,
    ) -> Result<Self, String> {
        match object.get("discovery") {
            None | Some(Value::Null) => Ok(Self::Inline),
            Some(Value::String(said)) if said == "inline" => Ok(Self::Inline),
            Some(Value::String(said)) if said == "deferred" => Ok(Self::Deferred),
            Some(other) => Err(format!(
                "tool '{tool}' discovery must be \"inline\" or \"deferred\", got: {other}"
            )),
        }
    }

    /// The catalog entry of `tool` under this discovery. A deferred entry is
    /// owned by the tool's own provenance (the SDK host's callback source); a
    /// tool that carries none stays inline.
    pub(crate) fn catalog_entry(self, tool: Arc<ToolDef>) -> meerkat_core::ToolCatalogEntry {
        match self {
            Self::Deferred => match tool.provenance.clone() {
                Some(provenance) => {
                    meerkat_core::ToolCatalogEntry::session_deferred(tool, true, provenance)
                }
                None => meerkat_core::ToolCatalogEntry::session_inline(tool, true),
            },
            Self::Inline => meerkat_core::ToolCatalogEntry::session_inline(tool, true),
        }
    }
}

/// The `discovery` of each external tool of a `customize_build` answer, in
/// the order of its `external_tools`.
///
/// It is read from the wire beside [`super::types::ExternalToolDef`], the
/// released declaration of a customizer tool, which names no discovery. An
/// answer whose `external_tools` is no array, or an entry that is no object,
/// yields the default here and is refused by the typed read of the draft.
fn external_tool_discoveries(answer: &Value) -> Result<Vec<CallbackToolDiscovery>, String> {
    let Some(tools) = answer.get("external_tools").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    tools
        .iter()
        .map(|tool| match tool.as_object() {
            Some(object) => CallbackToolDiscovery::of_wire_tool(
                object
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                object,
            ),
            None => Ok(CallbackToolDiscovery::default()),
        })
        .collect()
}

/// The params of one `callback/call_tool` request: the build's routing
/// `scope_id`, the tool, its arguments, `requester`, the original requester
/// of the run the call serves, when the run has one, and `dedupe_key`, the
/// call's dedupe key, when the call has one. Both come from the run's
/// dispatch context only; a `requester` or a `dedupe_key` inside the
/// arguments is just an argument.
///
/// The key is the one Core makes for a call of a run's tool round
/// ([`meerkat_core::ToolCallDedupeKey`]) and hands to every kind of tool.
/// Delivery is at least once: a run that is resumed after a restart sends
/// the calls of a round whose results were not committed again, under the
/// same key, so a host tool whose effect must not happen twice deduplicates
/// on it. A call outside a round has none, and the request then carries no
/// `dedupe_key` member.
pub(crate) fn callback_call_tool_params(
    scope_id: &str,
    call: ToolCallView<'_>,
    requester: Option<&meerkat_core::TurnRequester>,
    dedupe_key: Option<&meerkat_core::ToolCallDedupeKey>,
) -> Result<Value, ToolError> {
    let arguments: Value =
        serde_json::from_str(call.args.get()).map_err(|err| ToolError::InvalidArguments {
            name: call.name.to_string(),
            reason: err.to_string(),
        })?;
    let mut params = json!({
        "scope_id": scope_id,
        "tool": call.name,
        "arguments": arguments,
    });
    if let Some(requester) = requester {
        params["requester"] = serde_json::to_value(requester).map_err(|error| {
            ToolError::execution_failed(format!("failed to encode the call's requester: {error}"))
        })?;
    }
    if let Some(dedupe_key) = dedupe_key {
        params["dedupe_key"] = serde_json::to_value(dedupe_key).map_err(|error| {
            ToolError::execution_failed(format!("failed to encode the call's dedupe key: {error}"))
        })?;
    }
    Ok(params)
}

struct GatewayCallbackToolDispatcher {
    bridge: Arc<dyn CallbackBridge>,
    /// The bridge's own way to call a host tool, when it has one (see
    /// [`GatewayAgentCustomizer::with_host_tool_calls`]).
    host_tool_calls: Option<Arc<dyn crate::host_tool_call::HostToolCalls>>,
    scope_id: String,
    tool_defs: Arc<[Arc<ToolDef>]>,
    /// One entry per tool, in the order of `tool_defs`: inline unless
    /// [`Self::with_discoveries`] said otherwise for it.
    tool_catalog: Arc<[meerkat_core::ToolCatalogEntry]>,
}

impl GatewayCallbackToolDispatcher {
    fn new(
        bridge: Arc<dyn CallbackBridge>,
        host_tool_calls: Option<Arc<dyn crate::host_tool_call::HostToolCalls>>,
        scope_id: String,
        external_tools: Vec<super::types::ExternalToolDef>,
    ) -> Self {
        // Callback provenance, as the rpc gateway's callback tools carry.
        // Profile, minimal and inherited tooling hand a delegate helper or
        // spawned child a ceiling over its parent's visible tools, and every
        // tool that ceiling includes must be witnessed by its provenance: a
        // delegate whose EFFECTIVE ceiling includes an unwitnessed SDK tool is
        // refused. Minimal selects only the comms tools, and overlays can
        // exclude a tool, so not every such delegate includes these. The
        // source is the SDK host, not this build's routing scope, so a
        // child's own build of the same host tool matches its parent's
        // witness.
        let tool_defs: Arc<[Arc<ToolDef>]> = external_tools
            .into_iter()
            .map(|tool| {
                Arc::new(ToolDef {
                    audience: Default::default(),
                    name: tool.name.into(),
                    description: tool.description,
                    input_schema: tool.input_schema,
                    provenance: Some(meerkat_core::types::ToolProvenance {
                        kind: meerkat_core::types::ToolSourceKind::Callback,
                        source_id: SDK_CALLBACK_SOURCE_ID.into(),
                        // Verified by the customizer before this dispatcher
                        // is built.
                        artifact: tool.artifact,
                    }),
                })
            })
            .collect::<Vec<_>>()
            .into();
        let tool_catalog = Self::catalog_of(&tool_defs, &[]);
        Self {
            bridge,
            host_tool_calls,
            scope_id,
            tool_defs,
            tool_catalog,
        }
    }

    /// Give each tool the discovery its wire object said: `discoveries` is in
    /// the order of the tools this dispatcher was built from, and a tool
    /// past its end keeps the default.
    fn with_discoveries(mut self, discoveries: &[CallbackToolDiscovery]) -> Self {
        self.tool_catalog = Self::catalog_of(&self.tool_defs, discoveries);
        self
    }

    fn catalog_of(
        tool_defs: &[Arc<ToolDef>],
        discoveries: &[CallbackToolDiscovery],
    ) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        tool_defs
            .iter()
            .enumerate()
            .map(|(index, tool)| {
                discoveries
                    .get(index)
                    .copied()
                    .unwrap_or_default()
                    .catalog_entry(Arc::clone(tool))
            })
            .collect::<Vec<_>>()
            .into()
    }

    /// Send one `callback/call_tool` request for `call`, naming `requester`
    /// when the run it serves has one and carrying `dedupe_key` when the
    /// call has one, wait for the SDK host's answer within the call's time
    /// `bounds`, and turn the answer into the call's result.
    async fn call_tool(
        &self,
        call: ToolCallView<'_>,
        requester: Option<&meerkat_core::TurnRequester>,
        dedupe_key: Option<meerkat_core::ToolCallDedupeKey>,
        bounds: crate::host_tool_call::HostToolCallBounds,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let params =
            callback_call_tool_params(&self.scope_id, call, requester, dedupe_key.as_ref())?;
        let answer = match self.host_tool_calls.as_ref() {
            Some(host_tool_calls) => {
                host_tool_calls
                    .call_host_tool(&self.scope_id, call.name, params, bounds)
                    .await
            }
            None => {
                crate::host_tool_call::call_over_request_only_bridge(
                    self.bridge.as_ref(),
                    &self.scope_id,
                    call.name,
                    params,
                    bounds,
                )
                .await
            }
        };
        match answer {
            Ok(result) => Ok(ToolResult {
                host_metadata: Default::default(),
                settlement_failures: Default::default(),
                tool_use_id: call.id.to_string(),
                content: callback_result_to_content(&result),
                is_error: false,
            }
            .into()),
            Err(failure) => Ok(crate::host_tool_call::failure_outcome(call, failure)),
        }
    }
}

#[async_trait]
impl AgentToolDispatcher for GatewayCallbackToolDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tool_defs.clone()
    }

    /// A fixed list of SDK-registered tools is its own exact registry: every
    /// advertised name dispatches through the callback and nothing else does.
    /// The list is fixed for the build, so a tool that may wait behind the
    /// deferred catalog is already an entry of it when the build decides
    /// whether to compose the catalog's control tools; nothing here can come
    /// to need them later.
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        Arc::clone(&self.tool_catalog)
    }

    /// The catalog's plan, with the gateway's host tool call limit added to
    /// the call's deadline chain (see [`crate::host_tool_call`]).
    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        _dispatch_context: &meerkat_core::ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == call.name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            })?;
        let resolution_context =
            resolution_context.with_deadline(crate::host_tool_call::deadline_contributor())?;
        entry
            .execution
            .resolve_default(resolution_context.deadlines().clone())
            .map_err(Into::into)
    }

    /// A call dispatched without its run's context: it names no requester
    /// and carries no dedupe key.
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.call_tool(
            call,
            None,
            None,
            crate::host_tool_call::HostToolCallBounds::of_limit(None),
        )
        .await
    }

    /// A `callback/call_tool` request that names the original requester of
    /// the run the call serves and carries the call's dedupe key, both from
    /// its dispatch context.
    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        self.call_tool(
            call,
            context.requester(),
            context.tool_call_dedupe_key(call),
            crate::host_tool_call::HostToolCallBounds::of_limit(Some(context)),
        )
        .await
    }

    /// [`Self::dispatch_with_context`] under the call's resolved plan: the
    /// call's time bounds are the plan's.
    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        match plan.mode() {
            meerkat_core::ToolExecutionMode::Fast => {
                self.call_tool(
                    call,
                    context.requester(),
                    context.tool_call_dedupe_key(call),
                    crate::host_tool_call::HostToolCallBounds::of_plan(context, plan),
                )
                .await
            }
            meerkat_core::ToolExecutionMode::Streaming
            | meerkat_core::ToolExecutionMode::Detached => Err(ToolError::unavailable(
                call.name,
                meerkat_core::ToolUnavailableReason::ExecutionModeOwnerUnavailable,
            )),
        }
    }
}

#[async_trait]
impl AgentCustomizer for GatewayAgentCustomizer {
    async fn customize_build(
        &self,
        context: &AgentBuildContext,
        spec: &DurableAgentSpec,
        draft: &mut AgentBuildDraft,
    ) -> Result<(), CustomizerError> {
        // The member's mob, sent beside the scope id. A host can serve
        // several mobs, and two of them can have a member of one name: the
        // SDK keeps one live scope per mob and member name. The mob is the
        // build's own, the one whose identity runtime issued this context,
        // so a bridge that serves the builds of several mobs names each
        // build's mob. A context without a mob leaves the member out; a mob
        // with an empty id refuses the build before anything is minted. The
        // mob's incarnation travels with its id: a mob created under the id
        // of a destroyed one is another incarnation, and the SDK releases
        // what it kept for the earlier one.
        let mob = callback_mob(&context.runtime_services).map_err(CustomizerError::BuildFailed)?;
        // Mint a per-build scope so the SDK can register external-tool handlers
        // in `customize_build` and have them dispatched back through
        // `callback/call_tool` — the same mechanism `build_agent` uses. Keyed by
        // identity for readability; the process's one counter makes it unique
        // per call across every bridge.
        let scope_id = format!(
            "customize-{}-{}",
            context.identity.as_str(),
            NEXT_CUSTOMIZE_SCOPE.fetch_add(1, Ordering::Relaxed)
        );
        let mut params = json!({
            "scope_id": scope_id,
            "context": serde_json::to_value(context)
                .map_err(|e| CustomizerError::Io(format!("serialize context: {e}")))?,
            "spec": serde_json::to_value(spec)
                .map_err(|e| CustomizerError::Io(format!("serialize spec: {e}")))?,
            "draft": serde_json::to_value(&*draft)
                .map_err(|e| CustomizerError::Io(format!("serialize draft: {e}")))?,
        });
        if let Some(mob) = mob {
            params["mob_id"] = Value::String(mob.id);
            params["mob_incarnation"] = Value::String(mob.incarnation);
        }
        let result = self
            .bridge
            .call("callback/agent_customizer/customize_build", params)
            .await
            .map_err(CustomizerError::Io)?;

        // Each external tool's `discovery`, read from the answer before the
        // typed read of the draft takes it: the draft's tool declaration
        // names none. An unknown discovery refuses the build like any other
        // malformed part of the draft.
        let discoveries = external_tool_discoveries(&result)
            .map_err(|reason| CustomizerError::Io(format!("deserialize draft: {reason}")))?;
        // The SDK returns the mutated draft. Deserialize and apply.
        let mut returned_draft: AgentBuildDraft = serde_json::from_value(result)
            .map_err(|e| CustomizerError::Io(format!("deserialize draft: {e}")))?;
        // Every callback tool's artifact reference is verified before any of
        // them is published.
        crate::tool_artifacts::verify_callback_artifacts(
            self.installed_artifacts.as_deref(),
            returned_draft
                .external_tools
                .iter()
                .map(|tool| (tool.name.as_str(), tool.artifact.as_ref())),
        )
        .map_err(|refusal| CustomizerError::ToolArtifactRefused(Box::new(refusal)))?;
        if !returned_draft.external_tools.is_empty() {
            returned_draft.local_external_tools = LocalExternalToolOverlay::new(Arc::new(
                GatewayCallbackToolDispatcher::new(
                    self.bridge.clone(),
                    self.host_tool_calls.clone(),
                    scope_id,
                    returned_draft.external_tools.clone(),
                )
                .with_discoveries(&discoveries),
            ));
        }
        *draft = returned_draft;
        Ok(())
    }

    async fn after_create(
        &self,
        identity: &AgentIdentity,
        session_id: &meerkat_core::types::SessionId,
        context: &SessionCreatedContext,
    ) -> Result<(), CustomizerError> {
        // The mob of the identity runtime this bridge serves, beside the
        // identity: this callback's context carries no services.
        let mob_id =
            callback_mob_id(&self.runtime_services).map_err(CustomizerError::BuildFailed)?;
        let mut params = json!({
            "identity": identity.as_str(),
            "session_id": session_id.to_string(),
            "model": context.model,
            "labels": context.labels,
            "system_prompt": context.system_prompt,
        });
        if let Some(mob_id) = mob_id {
            params["mob_id"] = Value::String(mob_id);
        }
        self.bridge
            .call("callback/agent_customizer/after_create", params)
            .await
            .map_err(CustomizerError::Io)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// REQ-39: Gateway TopologyProvider bridge
// ---------------------------------------------------------------------------

/// Gateway-side `TopologyProvider` that delegates to Python/TypeScript via JSON-RPC.
///
/// Wire shape of `callback/topology_provider/compute_edges` params:
///
/// ```json
/// { "target_identities": ["a:b", ...], "mob_id": "my-mob", "context": { "roster": [ ... ] } }
/// ```
///
/// `mob_id` is the id of the mob whose edges are asked: the mob of the
/// identity runtime this bridge serves, from the runtime services the
/// bridge was given ([`Self::with_runtime_services`]). It is left out,
/// never null and never empty, without them; a mob whose id is the empty
/// text is refused, and the host is not asked. It sits beside the context,
/// whose own members are unchanged.
pub struct GatewayTopologyProvider {
    bridge: Box<dyn CallbackBridge>,
    /// The runtime services of the identity runtime this bridge serves:
    /// their mob is the one `compute_edges` names. Empty: it names none.
    runtime_services: AgentRuntimeServices,
}

impl GatewayTopologyProvider {
    pub fn new(bridge: impl CallbackBridge + 'static) -> Self {
        Self {
            bridge: Box::new(bridge),
            runtime_services: AgentRuntimeServices::empty(),
        }
    }

    /// The runtime services of the identity runtime this bridge serves (the
    /// services that runtime was built with). `compute_edges` names their
    /// mob; without them it names none.
    #[must_use]
    pub fn with_runtime_services(mut self, runtime_services: AgentRuntimeServices) -> Self {
        self.runtime_services = runtime_services;
        self
    }
}

#[async_trait]
impl TopologyProvider for GatewayTopologyProvider {
    async fn compute_edges(
        &self,
        target_identities: &[AgentIdentity],
        context: &TopologyContext,
    ) -> Result<Vec<ManagedPeerEdge>, TopologyError> {
        let mob_id =
            callback_mob_id(&self.runtime_services).map_err(TopologyError::ProviderUnavailable)?;
        let id_strings: Vec<&str> = target_identities
            .iter()
            .map(AgentIdentity::as_str)
            .collect();
        let mut params = json!({
            "target_identities": id_strings,
            "context": serde_json::to_value(context)
                .map_err(|e| TopologyError::ProviderUnavailable(
                    format!("serialize topology context: {e}")
                ))?,
        });
        if let Some(mob_id) = mob_id {
            params["mob_id"] = Value::String(mob_id);
        }
        let result = self
            .bridge
            .call("callback/topology_provider/compute_edges", params)
            .await
            .map_err(TopologyError::ProviderUnavailable)?;

        serde_json::from_value(result)
            .map_err(|e| TopologyError::InvalidEdge(format!("deserialize compute_edges: {e}")))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[cfg(any(
    not(feature = "unit-split"),
    feature = "unit-part-3",
    feature = "unit-extension"
))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::Mutex;

    use super::super::types::{
        AgentAddressability, AgentRuntimeId, CheckpointVersion, ContinuityGeneration,
        ContinuityRecord, ContinuityResolveState, ExternalToolDef, FencingToken, LeaseGrant,
        ManagedPeerEdge, SessionSnapshot,
    };

    // -----------------------------------------------------------------------
    // Mock callback bridge
    // -----------------------------------------------------------------------

    /// Records calls and returns pre-configured responses.
    struct MockBridge {
        /// (method, params) for each call
        calls: Arc<Mutex<Vec<(String, Value)>>>,
        /// Response to return, keyed by method. Falls back to `Value::Null`.
        responses: Arc<Mutex<std::collections::HashMap<String, Result<Value, String>>>>,
    }

    impl MockBridge {
        fn new() -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                responses: Arc::new(Mutex::new(std::collections::HashMap::new())),
            }
        }

        async fn set_response(&self, method: &str, response: Result<Value, String>) {
            self.responses
                .lock()
                .await
                .insert(method.to_string(), response);
        }

        async fn last_call(&self) -> (String, Value) {
            self.calls
                .lock()
                .await
                .last()
                .cloned()
                .unwrap_or_else(|| (String::new(), Value::Null))
        }

        #[allow(dead_code)]
        async fn call_count(&self) -> usize {
            self.calls.lock().await.len()
        }
    }

    #[async_trait]
    impl CallbackBridge for Arc<MockBridge> {
        async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
            self.calls.lock().await.push((method.to_string(), params));
            let responses = self.responses.lock().await;
            match responses.get(method) {
                Some(Ok(v)) => Ok(v.clone()),
                Some(Err(e)) => Err(e.clone()),
                None => Ok(Value::Null),
            }
        }
    }

    // -----------------------------------------------------------------------
    // REQ-34: Structured RPC — error propagation
    // -----------------------------------------------------------------------

    #[cfg(feature = "extension-state")]
    #[tokio::test]
    async fn extension_gateway_continuity_refuses_unimplemented_history_without_callbacks() {
        let mock = Arc::new(MockBridge::new());
        let store = GatewayContinuityStore::new(mock.clone());
        assert!(matches!(
            store.enable_identity_binding_history().await,
            Err(ContinuityStoreError::UnsupportedAuthority {
                capability: "SDK-hosted identity binding history"
            })
        ));
        assert_eq!(mock.call_count().await, 0);
    }

    #[tokio::test]
    async fn continuity_session_owner_callback_preserves_exact_session_and_errors() {
        let mock = Arc::new(MockBridge::new());
        let store = GatewayContinuityStore::new(mock.clone());
        let session_id = meerkat_core::types::SessionId::new();
        let method = "callback/continuity_store/session_owner";
        mock.set_response(method, Ok(json!("triage:main"))).await;
        assert_eq!(
            store.session_owner(&session_id).await.unwrap(),
            Some(AgentIdentity::parse("triage:main").unwrap())
        );
        assert_eq!(
            mock.last_call().await,
            (
                method.to_string(),
                json!({ "session_id": session_id.to_string() })
            )
        );
        mock.set_response(method, Ok(Value::Null)).await;
        assert_eq!(store.session_owner(&session_id).await.unwrap(), None);
        mock.set_response(method, Ok(json!({"identity":"triage:main"})))
            .await;
        assert!(store.session_owner(&session_id).await.is_err());
        mock.set_response(method, Err("unsupported ownership lookup".to_string()))
            .await;
        assert!(store.session_owner(&session_id).await.is_err());
    }

    #[tokio::test]
    async fn test_identity_first_gateway_structured_rpc_error_propagation() {
        // REQ-34: Errors from provider operations must propagate as typed errors,
        // not be swallowed as notification-only.
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/continuity_store/resolve_many",
            Err("callback error: store unavailable".to_string()),
        )
        .await;

        let store = GatewayContinuityStore::new(mock.clone());
        let id = AgentIdentity::parse("test:agent").unwrap();
        let result = store.resolve_many(&[id]).await;
        assert!(result.is_err());
        match result.unwrap_err() {
            ContinuityStoreError::Io(msg) => {
                assert!(msg.contains("store unavailable"), "error: {msg}");
            }
            other => panic!("expected Io error, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_identity_first_gateway_lease_error_propagation() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/lease_provider/acquire_leases",
            Err("provider unavailable".to_string()),
        )
        .await;

        let provider = GatewayLeaseProvider::new(mock.clone());
        let id = AgentIdentity::parse("test:agent").unwrap();
        let result = provider.acquire_leases(&[id], "runtime-1").await;
        assert!(result.is_err());
        match result.unwrap_err() {
            LeaseError::Io(msg) => {
                assert!(msg.contains("provider unavailable"), "error: {msg}");
            }
            other => panic!("expected Io error, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_identity_first_gateway_roster_error_propagation() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/roster_provider/roster",
            Err("roster failed".to_string()),
        )
        .await;

        let provider = GatewayRosterProvider::new(mock.clone());
        let ctx = RosterContext {
            mob_definition: None,
            previous_identities: vec![],
        };
        let result = provider.roster(&ctx).await;
        assert!(result.is_err());
    }

    /// A roster row written in JSON that names tool overrides refuses the
    /// whole roster, typed (`RosterError::Refused`, which no caller answers
    /// with a stored spec), naming the row: the row type has no such member
    /// and would drop it, building the agent on its whole profile. A null
    /// member and a row without one are read as before.
    #[tokio::test]
    async fn a_roster_row_that_names_tool_overrides_refuses_the_roster() {
        async fn roster_of(rows: Value) -> Result<Vec<DurableAgentSpec>, RosterError> {
            let mock = Arc::new(MockBridge::new());
            mock.set_response("callback/roster_provider/roster", Ok(rows))
                .await;
            let ctx = RosterContext {
                mob_definition: None,
                previous_identities: vec![],
            };
            GatewayRosterProvider::new(mock).roster(&ctx).await
        }
        let row = |identity: &str| json!({ "identity": identity, "profile": "worker" });

        let mut overridden = row("desk:two");
        overridden["tool_overrides"] = json!({ "families": { "memory": "disable" } });
        match roster_of(json!([row("desk:one"), overridden])).await {
            Err(RosterError::Refused(message)) => {
                assert!(
                    message.contains("roster row 'desk:two' names `tool_overrides`"),
                    "{message}"
                );
            }
            other => panic!("the roster is refused, got {other:?}"),
        }
        // An empty value still names the member: it is refused too.
        let mut reset = row("desk:two");
        reset["tool_overrides"] = json!({});
        assert!(matches!(
            roster_of(json!([reset])).await,
            Err(RosterError::Refused(_))
        ));

        let mut null_member = row("desk:two");
        null_member["tool_overrides"] = Value::Null;
        let read = roster_of(json!([row("desk:one"), null_member]))
            .await
            .expect("a null member names nothing");
        let identities: Vec<&str> = read.iter().map(|spec| spec.identity.as_str()).collect();
        assert_eq!(identities, ["desk:one", "desk:two"]);

        // The one refusal every JSON ingress of roster rows asks, the
        // launch option of a gateway included: the same rows, the same
        // answer.
        let mut overridden = row("desk:two");
        overridden["tool_overrides"] = json!({ "families": { "memory": "disable" } });
        let by_the_callback = roster_of(json!([row("desk:one"), overridden]))
            .await
            .expect_err("refused");
        let by_the_shared_check =
            refuse_roster_rows_naming_tool_overrides(&json!([row("desk:one"), overridden]))
                .expect_err("refused");
        assert_eq!(by_the_callback.to_string(), by_the_shared_check.to_string());
        assert!(matches!(by_the_shared_check, RosterError::Refused(_)));
        assert!(
            refuse_roster_rows_naming_tool_overrides(&json!([row("desk:one")])).is_ok(),
            "rows that name none are read as before"
        );
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_error_propagation() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Err("build failed".to_string()),
        )
        .await;

        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let id = AgentIdentity::parse("test:agent").unwrap();
        let context = AgentBuildContext {
            identity: id.clone(),
            active_peers: vec![],
            managed_edges: vec![],
            runtime_services: Default::default(),
        };
        let spec = DurableAgentSpec {
            identity: id,
            profile: meerkat_mob::ProfileName::from("default"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: vec![],
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        };
        let mut draft = AgentBuildDraft {
            compaction_curator: Default::default(),
            model: None,
            system_prompt: None,
            additional_instructions: vec![],
            labels: BTreeMap::new(),
            app_context: None,
            external_tools: vec![],
            local_external_tools: Default::default(),
            provider_params: None,
        };
        let result = customizer
            .customize_build(&context, &spec, &mut draft)
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_identity_first_gateway_topology_error_propagation() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/topology_provider/compute_edges",
            Err("topology unavailable".to_string()),
        )
        .await;

        let provider = GatewayTopologyProvider::new(mock.clone());
        let id = AgentIdentity::parse("test:agent").unwrap();
        let ctx = TopologyContext { roster: vec![] };
        let result = provider.compute_edges(&[id], &ctx).await;
        assert!(result.is_err());
    }

    // -----------------------------------------------------------------------
    // REQ-35: ContinuityStore bridge
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_identity_first_gateway_continuity_store_resolve_many() {
        let mock = Arc::new(MockBridge::new());

        // Set up response: one Ready, one Uninitialized
        let record = ContinuityRecord {
            identity: AgentIdentity::parse("agent:alpha").unwrap(),
            agent_runtime_id: AgentRuntimeId::parse("rt-001").unwrap(),
            session_id: meerkat_core::types::SessionId::new(),
            generation: ContinuityGeneration::new(0),
            checkpoint_version: CheckpointVersion::new(5),
        };
        let mut response_map = BTreeMap::new();
        response_map.insert(
            AgentIdentity::parse("agent:alpha").unwrap(),
            ContinuityResolveState::Ready {
                record: record.clone(),
            },
        );
        response_map.insert(
            AgentIdentity::parse("agent:beta").unwrap(),
            ContinuityResolveState::Uninitialized,
        );
        mock.set_response(
            "callback/continuity_store/resolve_many",
            Ok(serde_json::to_value(&response_map).unwrap()),
        )
        .await;

        let store = GatewayContinuityStore::new(mock.clone());
        let ids = vec![
            AgentIdentity::parse("agent:alpha").unwrap(),
            AgentIdentity::parse("agent:beta").unwrap(),
        ];
        let result = store.resolve_many(&ids).await.unwrap();
        assert_eq!(result.len(), 2);

        // Verify identity strings were sent correctly
        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/continuity_store/resolve_many");
        let sent_ids = params["identities"].as_array().unwrap();
        assert_eq!(sent_ids[0].as_str().unwrap(), "agent:alpha");
        assert_eq!(sent_ids[1].as_str().unwrap(), "agent:beta");

        // Verify deserialized correctly
        match &result[&AgentIdentity::parse("agent:alpha").unwrap()] {
            ContinuityResolveState::Ready { record: r } => {
                assert_eq!(r.identity, record.identity);
                assert_eq!(r.checkpoint_version, CheckpointVersion::new(5));
            }
            other => panic!("expected Ready, got: {other:?}"),
        }
        assert!(matches!(
            result[&AgentIdentity::parse("agent:beta").unwrap()],
            ContinuityResolveState::Uninitialized
        ));
    }

    #[tokio::test]
    async fn test_identity_first_gateway_continuity_store_load_snapshot() {
        let mock = Arc::new(MockBridge::new());
        let snapshot = SessionSnapshot {
            data: b"test session data".to_vec(),
        };
        mock.set_response(
            "callback/continuity_store/load_session_snapshot",
            Ok(serde_json::to_value(&snapshot).unwrap()),
        )
        .await;

        let store = GatewayContinuityStore::new(mock.clone());
        let sid = meerkat_core::types::SessionId::new();
        let result = store.load_session_snapshot(&sid).await.unwrap();
        assert!(result.is_some());
        assert_eq!(result.unwrap().data, b"test session data");

        // Verify session_id was sent as string
        let (_, params) = mock.last_call().await;
        assert_eq!(params["session_id"].as_str().unwrap(), sid.to_string());
    }

    #[tokio::test]
    async fn test_identity_first_gateway_continuity_store_load_snapshot_null() {
        let mock = Arc::new(MockBridge::new());
        // null response means no snapshot found
        mock.set_response(
            "callback/continuity_store/load_session_snapshot",
            Ok(Value::Null),
        )
        .await;

        let store = GatewayContinuityStore::new(mock.clone());
        let sid = meerkat_core::types::SessionId::new();
        let result = store.load_session_snapshot(&sid).await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_identity_first_gateway_continuity_store_save_snapshot() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/continuity_store/save_session_snapshot",
            Ok(Value::Null),
        )
        .await;

        let store = GatewayContinuityStore::new(mock.clone());
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        let sid = meerkat_core::types::SessionId::new();
        let snapshot = SessionSnapshot {
            data: b"checkpoint data".to_vec(),
        };

        store
            .save_session_snapshot(
                &id,
                &sid,
                ContinuityGeneration::new(2),
                CheckpointVersion::new(7),
                FencingToken::new(42),
                &snapshot,
            )
            .await
            .unwrap();

        // Verify wire format: newtypes serialize as expected
        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/continuity_store/save_session_snapshot");
        assert_eq!(params["identity"].as_str().unwrap(), "agent:alpha");
        assert_eq!(params["session_id"].as_str().unwrap(), sid.to_string());
        assert_eq!(params["generation"].as_u64().unwrap(), 2);
        assert_eq!(params["version"].as_u64().unwrap(), 7);
        assert_eq!(params["fencing_token"].as_u64().unwrap(), 42);
        // snapshot should be {"data": "<base64>"} per spec TYPE-22
        assert!(params["snapshot"].is_object());
        assert!(
            params["snapshot"]
                .get("data")
                .and_then(|d| d.as_str())
                .is_some()
        );
    }

    #[tokio::test]
    async fn test_identity_first_gateway_continuity_store_save_snapshot_error() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/continuity_store/save_session_snapshot",
            Err("callback error: stale_fencing_token".to_string()),
        )
        .await;

        let store = GatewayContinuityStore::new(mock.clone());
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        let sid = meerkat_core::types::SessionId::new();
        let snapshot = SessionSnapshot {
            data: vec![1, 2, 3],
        };
        let result = store
            .save_session_snapshot(
                &id,
                &sid,
                ContinuityGeneration::new(0),
                CheckpointVersion::new(1),
                FencingToken::new(1),
                &snapshot,
            )
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_identity_first_gateway_continuity_store_upsert_record() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/continuity_store/upsert_continuity_record",
            Ok(Value::Null),
        )
        .await;

        let store = GatewayContinuityStore::new(mock.clone());
        let record = ContinuityRecord {
            identity: AgentIdentity::parse("agent:alpha").unwrap(),
            agent_runtime_id: AgentRuntimeId::parse("rt-001").unwrap(),
            session_id: meerkat_core::types::SessionId::new(),
            generation: ContinuityGeneration::new(0),
            checkpoint_version: CheckpointVersion::new(0),
        };
        store
            .upsert_continuity_record(&record, FencingToken::new(10))
            .await
            .unwrap();

        let (_, params) = mock.last_call().await;
        assert_eq!(params["fencing_token"].as_u64().unwrap(), 10);
        // record should be a nested object
        assert!(params["record"].is_object());
        assert_eq!(
            params["record"]["identity"].as_str().unwrap(),
            "agent:alpha"
        );
    }

    #[tokio::test]
    async fn test_identity_first_gateway_continuity_store_delete_record() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/continuity_store/delete_continuity_record",
            Ok(Value::Null),
        )
        .await;

        let store = GatewayContinuityStore::new(mock.clone());
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        store
            .delete_continuity_record(&id, FencingToken::new(99))
            .await
            .unwrap();

        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/continuity_store/delete_continuity_record");
        assert_eq!(params["identity"].as_str().unwrap(), "agent:alpha");
        assert_eq!(params["fencing_token"].as_u64().unwrap(), 99);
    }

    // -----------------------------------------------------------------------
    // REQ-36: LeaseProvider bridge
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_identity_first_gateway_lease_provider_acquire() {
        let mock = Arc::new(MockBridge::new());
        let grant = LeaseGrant {
            identity: AgentIdentity::parse("agent:alpha").unwrap(),
            fencing_token: FencingToken::new(1),
            ttl: Duration::from_secs(30),
        };
        let mut response_map = BTreeMap::new();
        response_map.insert(
            AgentIdentity::parse("agent:alpha").unwrap(),
            LeaseAcquireResult::Acquired(grant),
        );
        mock.set_response(
            "callback/lease_provider/acquire_leases",
            Ok(serde_json::to_value(&response_map).unwrap()),
        )
        .await;

        let provider = GatewayLeaseProvider::new(mock.clone());
        let ids = vec![AgentIdentity::parse("agent:alpha").unwrap()];
        let result = provider.acquire_leases(&ids, "runtime-1").await.unwrap();
        assert_eq!(result.len(), 1);

        // Verify wire format
        let (_, params) = mock.last_call().await;
        assert_eq!(params["identities"][0].as_str().unwrap(), "agent:alpha");
        assert_eq!(params["runtime_instance"].as_str().unwrap(), "runtime-1");

        // Verify result deserialization
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        match &result[&id] {
            LeaseAcquireResult::Acquired(g) => {
                assert_eq!(g.fencing_token, FencingToken::new(1));
                assert_eq!(g.ttl, Duration::from_secs(30));
            }
            other => panic!("expected Acquired, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_identity_first_gateway_lease_provider_renew() {
        let mock = Arc::new(MockBridge::new());
        let renewed_grant = LeaseGrant {
            identity: AgentIdentity::parse("agent:alpha").unwrap(),
            fencing_token: FencingToken::new(1),
            ttl: Duration::from_secs(30),
        };
        let mut response_map = BTreeMap::new();
        response_map.insert(
            AgentIdentity::parse("agent:alpha").unwrap(),
            LeaseRenewResult::Renewed(renewed_grant.clone()),
        );
        mock.set_response(
            "callback/lease_provider/renew_leases",
            Ok(serde_json::to_value(&response_map).unwrap()),
        )
        .await;

        let provider = GatewayLeaseProvider::new(mock.clone());
        let grants = vec![renewed_grant];
        let result = provider.renew_leases(&grants).await.unwrap();
        assert_eq!(result.len(), 1);

        // Verify grants were serialized with ttl as ms
        let (_, params) = mock.last_call().await;
        let sent_grants = params["grants"].as_array().unwrap();
        assert_eq!(sent_grants[0]["ttl"].as_u64().unwrap(), 30000);
    }

    #[tokio::test]
    async fn test_identity_first_gateway_lease_provider_release() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/lease_provider/release_leases", Ok(Value::Null))
            .await;

        let provider = GatewayLeaseProvider::new(mock.clone());
        let grants = vec![LeaseGrant {
            identity: AgentIdentity::parse("agent:alpha").unwrap(),
            fencing_token: FencingToken::new(5),
            ttl: Duration::from_secs(10),
        }];
        provider.release_leases(&grants).await.unwrap();

        let (method, _) = mock.last_call().await;
        assert_eq!(method, "callback/lease_provider/release_leases");
    }

    // -----------------------------------------------------------------------
    // REQ-37: RosterProvider bridge
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_identity_first_gateway_roster_provider_roster() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/roster_provider/roster",
            Ok(json!([
                {
                    "identity": "triage:main",
                    "profile": "default",
                    "addressability": "addressable",
                    "display_name": "Triage",
                    "labels": { "role": "triage" },
                    "context": { "key": "value" },
                    "additional_instructions": ["Be helpful."],
                    "runtime_mode_override": "turn_driven",
                    "backend": "external",
                    "binding": {
                        "kind": "external",
                        "address": "tcp://127.0.0.1:4777",
                        "identity": {
                            "kind": "ed25519_public_key",
                            "public_key": "ed25519:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="
                        }
                    }
                }
            ])),
        )
        .await;

        let provider = GatewayRosterProvider::new(mock.clone());
        let ctx = RosterContext {
            mob_definition: None,
            previous_identities: vec![AgentIdentity::parse("old:agent").unwrap()],
        };
        let result = provider.roster(&ctx).await.unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].identity.as_str(), "triage:main");
        assert_eq!(result[0].display_name.as_ref().unwrap().as_str(), "Triage");
        assert_eq!(result[0].labels["role"], "triage");
        assert_eq!(result[0].additional_instructions[0], "Be helpful.");
        assert_eq!(
            result[0].runtime_mode_override,
            Some(meerkat_mob::MobRuntimeMode::TurnDriven)
        );
        assert_eq!(
            result[0].backend,
            Some(meerkat_mob::MobBackendKind::External)
        );
        assert!(matches!(
            result[0].binding,
            Some(meerkat_contracts::WireRuntimeBinding::External { .. })
        ));

        // Verify previous_identities was sent inside the `context` envelope
        // the SDK dispatchers read (`params.context`).
        let (_, params) = mock.last_call().await;
        let prev = params["context"]["previous_identities"].as_array().unwrap();
        assert_eq!(prev[0].as_str().unwrap(), "old:agent");
        assert!(params["context"]["mob_definition"].is_null());
        assert!(
            params.get("previous_identities").is_none(),
            "roster context must not be flattened into the params root: {params}"
        );
    }

    /// Regression for the SDK-side "empty roster context" defect: the Python
    /// and TypeScript dispatchers hand `params.context` to the host callback,
    /// so the mob definition and previous identities must travel there.
    #[tokio::test]
    async fn test_identity_first_gateway_roster_context_carries_mob_definition_under_context() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/roster_provider/roster", Ok(json!([])))
            .await;

        let definition = meerkat_mob::MobDefinition::from_toml(
            r#"
[mob]
id = "roster-context-envelope"

[profiles.default]
model = "gpt-5.5"
"#,
        )
        .expect("parse mob definition");
        let provider = GatewayRosterProvider::new(mock.clone());
        let ctx = RosterContext {
            mob_definition: Some(definition),
            previous_identities: vec![
                AgentIdentity::parse("agent:alice").unwrap(),
                AgentIdentity::parse("agent:bob").unwrap(),
            ],
        };
        provider.roster(&ctx).await.unwrap();

        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/roster_provider/roster");
        let context = params
            .get("context")
            .expect("roster params carry a `context` envelope");
        assert_eq!(
            context["mob_definition"]["id"],
            json!("roster-context-envelope")
        );
        assert!(
            context["mob_definition"]["profiles"]["default"].is_object(),
            "mob definition profiles must survive serialization: {context}"
        );
        assert_eq!(
            context["previous_identities"],
            json!(["agent:alice", "agent:bob"])
        );
    }

    // -----------------------------------------------------------------------
    // REQ-38: AgentCustomizer bridge
    // -----------------------------------------------------------------------

    fn artifact_test_context() -> (AgentBuildContext, DurableAgentSpec, AgentBuildDraft) {
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        let context = AgentBuildContext {
            identity: id.clone(),
            active_peers: vec![],
            managed_edges: vec![],
            runtime_services: Default::default(),
        };
        let spec = DurableAgentSpec {
            identity: id,
            profile: meerkat_mob::ProfileName::from("default"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: vec![],
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        };
        let draft = AgentBuildDraft {
            compaction_curator: Default::default(),
            model: None,
            system_prompt: None,
            additional_instructions: vec![],
            labels: BTreeMap::new(),
            app_context: None,
            external_tools: vec![],
            local_external_tools: Default::default(),
            provider_params: None,
        };
        (context, spec, draft)
    }

    fn draft_with_tool(artifact: Option<meerkat_core::ToolArtifactRef>) -> AgentBuildDraft {
        let (_, _, mut draft) = artifact_test_context();
        draft.external_tools = vec![ExternalToolDef {
            name: "forecast".to_string(),
            description: "Weather forecast".to_string(),
            input_schema: json!({"type": "object"}),
            artifact,
        }];
        draft
    }

    fn weather_artifact(digest: &str) -> meerkat_core::ToolArtifactRef {
        meerkat_core::ToolArtifactRef::new("ext.weather", digest).unwrap()
    }

    fn installed_weather() -> Option<Arc<crate::tool_artifacts::InstalledArtifacts>> {
        Some(Arc::new(
            crate::tool_artifacts::InstalledArtifacts::new([weather_artifact("sha256:aa")])
                .unwrap(),
        ))
    }

    #[test]
    fn a_verified_callback_tool_carries_its_artifact_beside_the_sdk_host_source() {
        let mock = Arc::new(MockBridge::new());
        let dispatcher = GatewayCallbackToolDispatcher::new(
            Arc::new(mock) as Arc<dyn CallbackBridge>,
            None,
            "customize-agent:alpha-1".to_string(),
            draft_with_tool(Some(weather_artifact("sha256:aa"))).external_tools,
        );
        let tools = dispatcher.tools();
        let provenance = tools[0].provenance.as_ref().expect("callback provenance");
        assert_eq!(provenance.artifact, Some(weather_artifact("sha256:aa")));
        assert_eq!(provenance.source_id.as_str(), SDK_CALLBACK_SOURCE_ID);
    }

    /// Two customizer builds for one SDK host keep their own routing scopes
    /// and stamp one callback source, so a witness recorded against either
    /// matches the other.
    #[test]
    fn two_customizer_builds_of_one_sdk_host_stamp_one_callback_source() {
        let mock: Arc<dyn CallbackBridge> = Arc::new(Arc::new(MockBridge::new()));
        let first = GatewayCallbackToolDispatcher::new(
            Arc::clone(&mock),
            None,
            "customize-agent:alpha-1".to_string(),
            draft_with_tool(None).external_tools,
        );
        let second = GatewayCallbackToolDispatcher::new(
            mock,
            None,
            "customize-agent:alpha-2".to_string(),
            draft_with_tool(None).external_tools,
        );
        assert_ne!(first.scope_id, second.scope_id, "routing stays per build");
        let source = |dispatcher: &GatewayCallbackToolDispatcher| {
            dispatcher.tools()[0]
                .provenance
                .clone()
                .expect("callback provenance")
        };
        assert!(
            source(&first).same_source(&source(&second)),
            "one SDK host, one callback source: {:?} vs {:?}",
            source(&first),
            source(&second)
        );
    }

    #[tokio::test]
    async fn customize_build_publishes_a_tool_whose_artifact_verifies() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(draft_with_tool(Some(weather_artifact("sha256:aa")))).unwrap()),
        )
        .await;
        let customizer =
            GatewayAgentCustomizer::new(mock.clone()).with_installed_artifacts(installed_weather());
        let (context, spec, mut draft) = artifact_test_context();
        customizer
            .customize_build(&context, &spec, &mut draft)
            .await
            .unwrap();
        assert_eq!(
            draft.external_tools[0].artifact,
            Some(weather_artifact("sha256:aa"))
        );
    }

    #[tokio::test]
    async fn customize_build_refuses_mismatched_unassociated_and_unverifiable_artifacts() {
        let cases = [
            (
                installed_weather(),
                Some(weather_artifact("sha256:bb")),
                "digest",
            ),
            (installed_weather(), None, "names none"),
            (
                None,
                Some(weather_artifact("sha256:aa")),
                "no installed artifacts",
            ),
        ];
        for (installed, artifact, expected) in cases {
            let mock = Arc::new(MockBridge::new());
            mock.set_response(
                "callback/agent_customizer/customize_build",
                Ok(serde_json::to_value(draft_with_tool(artifact)).unwrap()),
            )
            .await;
            let customizer =
                GatewayAgentCustomizer::new(mock.clone()).with_installed_artifacts(installed);
            let (context, spec, mut draft) = artifact_test_context();
            let error = customizer
                .customize_build(&context, &spec, &mut draft)
                .await
                .expect_err("the build is refused");
            let CustomizerError::ToolArtifactRefused(refusal) = &error else {
                panic!("typed build refusal, got {error:?}");
            };
            assert_eq!(refusal.tool(), "forecast");
            let message = error.to_string();
            assert!(
                message.starts_with(crate::tool_artifacts::ToolArtifactRefusal::KIND)
                    && message.contains(expected),
                "{message}"
            );
            assert!(
                draft.external_tools.is_empty(),
                "nothing from a refused build is published"
            );
        }
    }

    /// One external tool as an SDK host writes it into the draft it returns.
    fn wire_tool(name: &str) -> Value {
        json!({
            "name": name,
            "description": format!("host tool {name}"),
            "input_schema": {"type": "object"}
        })
    }

    /// The answer of an SDK host whose `customize_build` returned `tools`,
    /// wire objects, as its draft's external tools.
    fn customize_answer(tools: Value) -> Value {
        let (_, _, draft) = artifact_test_context();
        let mut answer = serde_json::to_value(draft).unwrap();
        answer["external_tools"] = tools;
        answer
    }

    /// A customizer tool's `discovery` decides its entry in the catalog of
    /// the tools its build publishes: `"deferred"` makes it an entry that may
    /// wait behind the deferred catalog, owned by the SDK host's callback
    /// source; no key, `null` and `"inline"` leave it the inline entry it
    /// was. Every tool stays listed, in the draft and in the published
    /// tools, and the catalog stays exact.
    #[tokio::test]
    async fn customize_build_publishes_a_tool_that_opts_into_discovery_as_a_deferred_entry() {
        let with_discovery = |name: &str, discovery: Value| {
            let mut tool = wire_tool(name);
            tool["discovery"] = discovery;
            tool
        };
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(customize_answer(json!([
                wire_tool("no_key"),
                with_discovery("null_key", Value::Null),
                with_discovery("said_inline", json!("inline")),
                with_discovery("opted_in", json!("deferred")),
            ]))),
        )
        .await;
        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let (context, spec, mut draft) = artifact_test_context();
        customizer
            .customize_build(&context, &spec, &mut draft)
            .await
            .unwrap();
        let names = ["no_key", "null_key", "said_inline", "opted_in"];
        assert_eq!(
            draft
                .external_tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            names
        );
        let published = draft
            .local_external_tools
            .dispatcher()
            .expect("the build's published tools");
        assert_eq!(
            published
                .tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>(),
            names
        );
        let inline = meerkat_core::ToolCatalogDeferredEligibility::InlineOnly;
        assert_eq!(
            published
                .tool_catalog()
                .iter()
                .map(|entry| (
                    entry.tool.name.to_string(),
                    entry.deferred_eligibility.clone()
                ))
                .collect::<Vec<_>>(),
            vec![
                ("no_key".to_string(), inline.clone()),
                ("null_key".to_string(), inline.clone()),
                ("said_inline".to_string(), inline),
                (
                    "opted_in".to_string(),
                    meerkat_core::ToolCatalogDeferredEligibility::DeferredEligible {
                        provenance: meerkat_core::types::ToolProvenance {
                            kind: meerkat_core::types::ToolSourceKind::Callback,
                            source_id: SDK_CALLBACK_SOURCE_ID.into(),
                            artifact: None,
                        },
                    }
                ),
            ]
        );
        assert!(
            published.tool_catalog_capabilities().exact_catalog,
            "a build's customizer tools are their own exact catalog"
        );
    }

    /// A `discovery` that is neither `"inline"` nor `"deferred"` refuses the
    /// build, and nothing of the refused answer is published.
    #[tokio::test]
    async fn customize_build_refuses_a_tool_with_an_unknown_discovery() {
        for discovery in [
            json!("lazy"),
            json!("Deferred"),
            json!(""),
            json!(true),
            json!(1),
        ] {
            let mut tool = wire_tool("weekly_report");
            tool["discovery"] = discovery.clone();
            let mock = Arc::new(MockBridge::new());
            mock.set_response(
                "callback/agent_customizer/customize_build",
                Ok(customize_answer(json!([tool]))),
            )
            .await;
            let customizer = GatewayAgentCustomizer::new(mock.clone());
            let (context, spec, mut draft) = artifact_test_context();
            let refusal = customizer
                .customize_build(&context, &spec, &mut draft)
                .await
                .err()
                .map(|error| error.to_string());
            assert!(
                refusal.as_deref().is_some_and(|reason| {
                    reason.contains("weekly_report") && reason.contains("discovery")
                }),
                "discovery {discovery} is refused with a reason that names the tool and the \
                 key: {refusal:?}"
            );
            assert!(
                draft.external_tools.is_empty() && !draft.local_external_tools.is_some(),
                "nothing from a refused build is published"
            );
        }
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_customize_build() {
        let mock = Arc::new(MockBridge::new());

        // The SDK returns the mutated draft
        let returned_draft = AgentBuildDraft {
            compaction_curator: Default::default(),
            model: Some("gpt-5".to_string()),
            system_prompt: Some("You are a helpful agent.".to_string()),
            additional_instructions: vec!["Be concise.".to_string()],
            labels: {
                let mut m = BTreeMap::new();
                m.insert("custom".to_string(), "label".to_string());
                m
            },
            app_context: Some(json!({"injected": true})),
            external_tools: vec![ExternalToolDef {
                name: "my_tool".to_string(),
                description: "A custom tool".to_string(),
                input_schema: json!({"type": "object", "properties": {"x": {"type": "string"}}}),
                artifact: None,
            }],
            local_external_tools: Default::default(),
            provider_params: None,
        };
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(&returned_draft).unwrap()),
        )
        .await;

        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        let context = AgentBuildContext {
            identity: id.clone(),
            active_peers: vec![AgentIdentity::parse("agent:beta").unwrap()],
            managed_edges: vec![
                ManagedPeerEdge::new(
                    AgentIdentity::parse("agent:alpha").unwrap(),
                    AgentIdentity::parse("agent:beta").unwrap(),
                )
                .unwrap(),
            ],
            runtime_services: Default::default(),
        };
        let spec = DurableAgentSpec {
            identity: id,
            profile: meerkat_mob::ProfileName::from("default"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: vec![],
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        };
        let mut draft = AgentBuildDraft {
            compaction_curator: Default::default(),
            model: None,
            system_prompt: None,
            additional_instructions: vec![],
            labels: BTreeMap::new(),
            app_context: None,
            external_tools: vec![],
            local_external_tools: Default::default(),
            provider_params: None,
        };

        customizer
            .customize_build(&context, &spec, &mut draft)
            .await
            .unwrap();

        // Verify draft was mutated
        assert_eq!(draft.model.as_deref(), Some("gpt-5"));
        assert_eq!(
            draft.system_prompt.as_deref(),
            Some("You are a helpful agent.")
        );
        assert_eq!(draft.additional_instructions, vec!["Be concise."]);
        assert_eq!(draft.labels["custom"], "label");
        assert_eq!(draft.external_tools.len(), 1);
        assert_eq!(draft.external_tools[0].name, "my_tool");
        let dispatcher = draft
            .local_external_tools
            .dispatcher()
            .expect("SDK external_tools should install a local callback dispatcher");
        assert_eq!(dispatcher.tools().len(), 1);
        assert_eq!(dispatcher.tools()[0].name.as_ref(), "my_tool");
        // Each SDK tool is witnessable, so a parent tool ceiling over the
        // member's visible tools (profile, minimal and inherited delegate
        // tooling) can include it instead of refusing the delegate.
        let (_, sent) = mock.last_call().await;
        // The routing scope stays this build's own; the source names the SDK
        // host.
        let scope = sent["scope_id"].as_str().expect("scope id");
        assert!(scope.starts_with("customize-agent:alpha-"), "{scope}");
        let tools = dispatcher.tools();
        let defs: Vec<ToolDef> = tools.iter().map(|tool| tool.as_ref().clone()).collect();
        for def in &defs {
            assert_eq!(
                def.provenance,
                Some(meerkat_core::types::ToolProvenance {
                    kind: meerkat_core::types::ToolSourceKind::Callback,
                    source_id: SDK_CALLBACK_SOURCE_ID.into(),
                    artifact: None,
                }),
                "{def:?}"
            );
        }
        let ceiling = meerkat_core::tool_scope::ToolFilter::Allow(
            defs.iter()
                .map(|def| meerkat_core::ToolName::new(def.name.to_string()))
                .collect(),
        );
        let witnesses = meerkat_core::tool_scope::filter_witnesses_for_tool_defs(&defs, &ceiling);
        meerkat_core::tool_scope::validate_witnessed_filter_authority(&ceiling, &witnesses)
            .expect("a ceiling over the SDK tools is fully witnessed");

        // Verify wire format sent to SDK
        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/agent_customizer/customize_build");
        // context.active_peers as string array
        let peers = params["context"]["active_peers"].as_array().unwrap();
        assert_eq!(peers[0].as_str().unwrap(), "agent:beta");
        // context.managed_edges as array of {a, b}
        let edges = params["context"]["managed_edges"].as_array().unwrap();
        assert!(edges[0]["a"].is_string());
        assert!(edges[0]["b"].is_string());
        // spec.identity as string
        assert_eq!(params["spec"]["identity"].as_str().unwrap(), "agent:alpha");
        // draft does NOT include resume_session
        assert!(params["draft"].get("resume_session").is_none());

        // customize_build mints a per-build tool-handler scope and ships it to
        // the SDK (parity with build_agent), so the SDK can register external-tool
        // handlers keyed by (scope_id, tool). The scope is identity-prefixed.
        let scope_id = params["scope_id"]
            .as_str()
            .expect("customize_build params must carry a scope_id")
            .to_string();
        assert!(
            scope_id.starts_with("customize-agent:alpha-"),
            "scope_id should be identity-prefixed, got {scope_id}"
        );

        // The installed dispatcher must route callback/call_tool to that SAME
        // per-build scope — NOT the bare identity — so the SDK handler map hits.
        let raw_args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "call-1",
            name: "my_tool",
            args: &raw_args,
        };
        dispatcher.dispatch(call).await.unwrap();
        let (call_method, call_params) = mock.last_call().await;
        assert_eq!(call_method, "callback/call_tool");
        assert_eq!(call_params["scope_id"].as_str().unwrap(), scope_id);
        assert_eq!(call_params["tool"].as_str().unwrap(), "my_tool");
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_scope_increments_per_build() {
        // customize_build runs again at each build of the member; each call must
        // mint a FRESH scope so the host re-registers handlers under the new scope.
        let mock = Arc::new(MockBridge::new());
        let returned_draft = AgentBuildDraft {
            compaction_curator: Default::default(),
            model: None,
            system_prompt: None,
            additional_instructions: vec![],
            labels: BTreeMap::new(),
            app_context: None,
            external_tools: vec![ExternalToolDef {
                name: "my_tool".to_string(),
                description: "A custom tool".to_string(),
                input_schema: json!({"type": "object"}),
                artifact: None,
            }],
            local_external_tools: Default::default(),
            provider_params: None,
        };
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(&returned_draft).unwrap()),
        )
        .await;

        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        let context = AgentBuildContext {
            identity: id.clone(),
            active_peers: vec![],
            managed_edges: vec![],
            runtime_services: Default::default(),
        };
        let spec = DurableAgentSpec {
            identity: id,
            profile: meerkat_mob::ProfileName::from("default"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: vec![],
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        };

        let mut scopes = Vec::new();
        for _ in 0..2 {
            let mut draft = AgentBuildDraft {
                compaction_curator: Default::default(),
                model: None,
                system_prompt: None,
                additional_instructions: vec![],
                labels: BTreeMap::new(),
                app_context: None,
                external_tools: vec![],
                local_external_tools: Default::default(),
                provider_params: None,
            };
            customizer
                .customize_build(&context, &spec, &mut draft)
                .await
                .unwrap();
            let (_, params) = mock.last_call().await;
            scopes.push(params["scope_id"].as_str().unwrap().to_string());
        }
        assert_ne!(scopes[0], scopes[1], "each build must get a fresh scope");
        assert!(scopes[0].starts_with("customize-agent:alpha-"));
        assert!(scopes[1].starts_with("customize-agent:alpha-"));
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizers_of_two_mobs_mint_distinct_scopes() {
        // Two customizer bridges of one process, built independently of each
        // other (a host with one bridge per mob), build the same member name.
        // The SDK routes a build's callback tools by scope id alone, so two
        // bridges of one process must never mint the same one.
        let mock = Arc::new(MockBridge::new());
        let returned_draft = AgentBuildDraft {
            compaction_curator: Default::default(),
            model: None,
            system_prompt: None,
            additional_instructions: vec![],
            labels: BTreeMap::new(),
            app_context: None,
            external_tools: vec![ExternalToolDef {
                name: "my_tool".to_string(),
                description: "A custom tool".to_string(),
                input_schema: json!({"type": "object"}),
                artifact: None,
            }],
            local_external_tools: Default::default(),
            provider_params: None,
        };
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(&returned_draft).unwrap()),
        )
        .await;

        let customizers = [
            GatewayAgentCustomizer::new(mock.clone()),
            GatewayAgentCustomizer::new(mock.clone()),
        ];
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        let context = AgentBuildContext {
            identity: id.clone(),
            active_peers: vec![],
            managed_edges: vec![],
            runtime_services: Default::default(),
        };
        let spec = DurableAgentSpec {
            identity: id,
            profile: meerkat_mob::ProfileName::from("default"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: vec![],
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        };

        let mut scopes = Vec::new();
        for customizer in &customizers {
            let mut draft = AgentBuildDraft {
                compaction_curator: Default::default(),
                model: None,
                system_prompt: None,
                additional_instructions: vec![],
                labels: BTreeMap::new(),
                app_context: None,
                external_tools: vec![],
                local_external_tools: Default::default(),
                provider_params: None,
            };
            customizer
                .customize_build(&context, &spec, &mut draft)
                .await
                .unwrap();
            let (_, params) = mock.last_call().await;
            scopes.push(params["scope_id"].as_str().unwrap().to_string());
        }
        assert_ne!(
            scopes[0], scopes[1],
            "two bridges of one process: two scopes"
        );
        assert!(scopes[0].starts_with("customize-agent:alpha-"));
        assert!(scopes[1].starts_with("customize-agent:alpha-"));
    }

    // Each mob publishes {mob_id}/__mob_supervisor__ process-wide, even
    // with separate stores. Hold the guard until the shared names are free.
    static NAMED_MOBS: Mutex<()> = Mutex::const_new(());
    static EMPTY_ID_MOB: Mutex<()> = Mutex::const_new(());

    async fn shutdown_mobs(mobs: impl IntoIterator<Item = crate::MobRuntime>) {
        for mob in mobs {
            mob.handle().shutdown().await.expect("shutdown");
        }
    }

    /// A mob runtime in memory whose handle answers `mob_id`: the mob a
    /// build context names through its runtime services.
    async fn mob_of(mob_id: &str, dir: &tempfile::TempDir) -> crate::MobRuntime {
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n\n[profiles.default]\nmodel = \"gpt-5.5\"\n"
        ))
        .expect("mob definition");
        let spec = crate::MobBootstrapSpec::ephemeral(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            dir.path().to_path_buf(),
            4,
            None,
        )
        .expect("bootstrap spec");
        crate::MobRuntime::bootstrap(spec)
            .await
            .expect("bootstrap runtime")
    }

    fn alpha_spec() -> DurableAgentSpec {
        DurableAgentSpec {
            identity: AgentIdentity::parse("agent:alpha").unwrap(),
            profile: meerkat_mob::ProfileName::from("default"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: vec![],
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        }
    }

    fn empty_draft() -> AgentBuildDraft {
        AgentBuildDraft {
            compaction_curator: Default::default(),
            model: None,
            system_prompt: None,
            additional_instructions: vec![],
            labels: BTreeMap::new(),
            app_context: None,
            external_tools: vec![],
            local_external_tools: Default::default(),
            provider_params: None,
        }
    }

    /// The context of a build of `agent:alpha` issued for the mob of `mob`,
    /// or for no mob.
    fn alpha_context(mob: Option<&crate::MobRuntime>) -> AgentBuildContext {
        AgentBuildContext {
            identity: AgentIdentity::parse("agent:alpha").unwrap(),
            active_peers: vec![],
            managed_edges: vec![],
            runtime_services: mob
                .map(|mob| super::super::types::AgentRuntimeServices::new(mob.handle()))
                .unwrap_or_default(),
        }
    }

    /// The names of the members of a JSON object, sorted.
    fn members_of(value: &Value) -> Vec<&str> {
        let mut members: Vec<&str> = value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        members
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizers_of_two_mobs_name_their_own_mob() {
        // Two customizer bridges of one process, one per mob, build a member
        // of one name. The SDK keeps one live scope per mob and member name,
        // so each callback names the mob its member belongs to, beside the
        // scope id and outside the context object.
        let _guard = NAMED_MOBS.lock().await;
        let dirs = [
            tempfile::tempdir().expect("fixture directory"),
            tempfile::tempdir().expect("fixture directory"),
        ];
        let mobs = [
            mob_of("customize-scope-mob-a", &dirs[0]).await,
            mob_of("customize-scope-mob-b", &dirs[1]).await,
        ];
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(empty_draft()).unwrap()),
        )
        .await;
        let customizers = [
            GatewayAgentCustomizer::new(mock.clone()),
            GatewayAgentCustomizer::new(mock.clone()),
        ];
        let spec = alpha_spec();
        let mut named = Vec::new();
        for (customizer, mob) in customizers.iter().zip(&mobs) {
            let mut draft = empty_draft();
            customizer
                .customize_build(&alpha_context(Some(mob)), &spec, &mut draft)
                .await
                .unwrap();
            let (_, params) = mock.last_call().await;
            named.push(params["mob_id"].clone());
            assert_eq!(params["context"]["identity"], "agent:alpha");
            assert_eq!(
                members_of(&params["context"]),
                ["active_peers", "identity", "managed_edges"],
                "the mob travels beside the context, not inside it"
            );
        }
        assert_eq!(
            named,
            [
                json!("customize-scope-mob-a"),
                json!("customize-scope-mob-b")
            ]
        );
        shutdown_mobs(mobs).await;
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_shared_by_two_mobs_names_each_builds_mob() {
        // The mob is the build's, not the bridge's: one bridge that serves
        // the builds of two mobs names each build's own mob.
        let _guard = NAMED_MOBS.lock().await;
        let dirs = [
            tempfile::tempdir().expect("fixture directory"),
            tempfile::tempdir().expect("fixture directory"),
        ];
        let mobs = [
            mob_of("customize-scope-mob-a", &dirs[0]).await,
            mob_of("customize-scope-mob-b", &dirs[1]).await,
        ];
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(empty_draft()).unwrap()),
        )
        .await;
        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let spec = alpha_spec();
        let mut named = Vec::new();
        for mob in [&mobs[0], &mobs[1], &mobs[0]] {
            let mut draft = empty_draft();
            customizer
                .customize_build(&alpha_context(Some(mob)), &spec, &mut draft)
                .await
                .unwrap();
            let (_, params) = mock.last_call().await;
            named.push(params["mob_id"].clone());
        }
        assert_eq!(
            named,
            [
                json!("customize-scope-mob-a"),
                json!("customize-scope-mob-b"),
                json!("customize-scope-mob-a")
            ]
        );
        shutdown_mobs(mobs).await;
    }

    #[tokio::test]
    async fn the_customize_callback_names_the_incarnation_of_the_members_mob() {
        // Beside the mob's id the callback names the mob's incarnation, as
        // the text of the mob handle's own. An SDK keeps its scopes by mob
        // id; the incarnation tells it which mob of that id a build is of.
        let _guard = NAMED_MOBS.lock().await;
        let dirs = [
            tempfile::tempdir().expect("fixture directory"),
            tempfile::tempdir().expect("fixture directory"),
        ];
        let mobs = [
            mob_of("customize-scope-mob-a", &dirs[0]).await,
            mob_of("customize-scope-mob-b", &dirs[1]).await,
        ];
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(empty_draft()).unwrap()),
        )
        .await;
        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let spec = alpha_spec();
        let mut named = Vec::new();
        for mob in &mobs {
            let mut draft = empty_draft();
            customizer
                .customize_build(&alpha_context(Some(mob)), &spec, &mut draft)
                .await
                .unwrap();
            let (_, params) = mock.last_call().await;
            assert_eq!(
                members_of(&params),
                [
                    "context",
                    "draft",
                    "mob_id",
                    "mob_incarnation",
                    "scope_id",
                    "spec"
                ],
                "a callback that names a mob names its incarnation beside it"
            );
            assert_eq!(
                members_of(&params["context"]),
                ["active_peers", "identity", "managed_edges"],
                "the incarnation travels beside the context, not inside it"
            );
            named.push(params["mob_incarnation"].clone());
        }
        assert_eq!(
            named,
            [
                json!(mobs[0].handle().incarnation().to_string()),
                json!(mobs[1].handle().incarnation().to_string())
            ]
        );
        assert_ne!(named[0], named[1], "two mobs: two incarnations");
        shutdown_mobs(mobs).await;
    }

    #[tokio::test]
    async fn a_mob_made_under_a_used_id_is_named_by_an_incarnation_of_its_own() {
        // A mob, its destroy, and a mob created under its id: the builds of
        // the two name the same mob id and two incarnations, each the text
        // of its own handle's. (One process keeps one mob of an id at a
        // time, so the first is destroyed before the second is made.)
        let _guard = NAMED_MOBS.lock().await;
        let dirs = [
            tempfile::tempdir().expect("fixture directory"),
            tempfile::tempdir().expect("fixture directory"),
        ];
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(empty_draft()).unwrap()),
        )
        .await;
        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let spec = alpha_spec();
        let mut named = Vec::new();
        let mut of_the_handles = Vec::new();
        for dir in &dirs {
            let mob = mob_of("customize-scope-mob-a", dir).await;
            let mut draft = empty_draft();
            customizer
                .customize_build(&alpha_context(Some(&mob)), &spec, &mut draft)
                .await
                .unwrap();
            let (_, params) = mock.last_call().await;
            assert_eq!(params["mob_id"], "customize-scope-mob-a");
            named.push(params["mob_incarnation"].clone());
            of_the_handles.push(json!(mob.handle().incarnation().to_string()));
            mob.handle().destroy().await.expect("the mob is destroyed");
            // Destroy replies before the actor retires its supervisor route.
            assert_eq!(
                mob.handle().actor_task_watch().wait().await,
                meerkat_mob::MobActorTaskWait::Returned
            );
        }
        // What the row stands on: the second mob was made under the first
        // one's id, and it has an incarnation of its own.
        assert_ne!(
            of_the_handles[0], of_the_handles[1],
            "a mob created under a used id has an incarnation of its own"
        );
        assert_eq!(
            named, of_the_handles,
            "each build names the incarnation of its own mob"
        );
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_without_a_mob_names_none() {
        // A build whose context carries no mob (a host that sets no runtime
        // services): the callback has the four members it had and no
        // `mob_id`, neither a null nor an empty string.
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(empty_draft()).unwrap()),
        )
        .await;
        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let spec = alpha_spec();
        let mut draft = empty_draft();
        customizer
            .customize_build(&alpha_context(None), &spec, &mut draft)
            .await
            .unwrap();
        let (_, params) = mock.last_call().await;
        assert_eq!(
            members_of(&params),
            ["context", "draft", "scope_id", "spec"]
        );
        assert_eq!(
            members_of(&params["context"]),
            ["active_peers", "identity", "managed_edges"]
        );
    }

    #[test]
    fn callback_result_string_becomes_single_text_block() {
        let blocks = callback_result_to_content(&json!({"content": "hello"}));
        let v = serde_json::to_value(&blocks).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["type"], "text");
        assert_eq!(v[0]["text"], "hello");
    }

    #[test]
    fn callback_result_content_blocks_preserves_image() {
        // Opt-in rich content: a callback/bridge tool hands the model an image
        // via `content_blocks` — the gateway must NOT flatten it to text.
        let blocks = callback_result_to_content(&json!({"content_blocks": [
            {"type": "text", "text": "see this"},
            {"type": "image", "media_type": "image/png", "source": "inline", "data": "aGVsbG8="},
        ]}));
        let v = serde_json::to_value(&blocks).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 2);
        assert_eq!(v[0]["type"], "text");
        assert_eq!(v[0]["text"], "see this");
        assert_eq!(v[1]["type"], "image");
        assert_eq!(v[1]["media_type"], "image/png");
        assert_eq!(v[1]["source"], "inline");
        assert_eq!(v[1]["data"], "aGVsbG8=");
    }

    #[test]
    fn callback_result_plain_content_array_is_not_reinterpreted_as_blocks() {
        // REGRESSION GUARD: a tool that returns a JSON array of *data* under the
        // legacy `content` key — even one whose elements look like content blocks
        // — must be serialized to a single text block, exactly as before 0.7.10.
        // Rich content is only honored via the explicit `content_blocks` field.
        let blocks = callback_result_to_content(&json!({
            "content": [{"type": "text", "text": "data"}]
        }));
        let v = serde_json::to_value(&blocks).unwrap();
        // Stays a SINGLE text block (NOT unwrapped into content blocks).
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["type"], "text");
        // The data array survives as the serialized text (key order is
        // serializer-defined, so round-trip rather than compare the raw string).
        let reparsed: serde_json::Value =
            serde_json::from_str(v[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(reparsed, json!([{"type": "text", "text": "data"}]));
    }

    #[test]
    fn callback_result_non_block_array_under_content_is_text() {
        let blocks = callback_result_to_content(&json!({"content": [1, 2, 3]}));
        let v = serde_json::to_value(&blocks).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["type"], "text");
        assert_eq!(v[0]["text"], "[1,2,3]");
    }

    #[test]
    fn callback_result_empty_content_blocks_falls_back_to_content() {
        // An empty `content_blocks` list is not valid rich content; fall back to
        // the legacy `content` text path.
        let blocks =
            callback_result_to_content(&json!({"content_blocks": [], "content": "fallback"}));
        let v = serde_json::to_value(&blocks).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["type"], "text");
        assert_eq!(v[0]["text"], "fallback");
    }

    #[test]
    fn callback_result_malformed_content_blocks_falls_back_to_content() {
        // A `content_blocks` value that is not a valid block list warns and falls
        // back to the `content` text path (never panics, never drops the result).
        let blocks = callback_result_to_content(&json!({
            "content_blocks": [{"type": "bogus_variant"}],
            "content": "fallback text",
        }));
        let v = serde_json::to_value(&blocks).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["type"], "text");
        assert_eq!(v[0]["text"], "fallback text");
    }

    #[test]
    fn callback_result_object_becomes_text_block() {
        let blocks = callback_result_to_content(&json!({"content": {"k": "v"}}));
        let v = serde_json::to_value(&blocks).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["type"], "text");
        assert_eq!(v[0]["text"], "{\"k\":\"v\"}");
    }

    #[test]
    fn callback_result_missing_content_serializes_whole_result() {
        let blocks = callback_result_to_content(&json!({"other": 1}));
        let v = serde_json::to_value(&blocks).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["type"], "text");
        assert_eq!(v[0]["text"], "{\"other\":1}");
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_after_create() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/agent_customizer/after_create", Ok(Value::Null))
            .await;

        let customizer = GatewayAgentCustomizer::new(mock.clone());
        let id = AgentIdentity::parse("agent:alpha").unwrap();
        let sid = meerkat_core::types::SessionId::new();
        let ctx = SessionCreatedContext {
            model: "gpt-5".to_string(),
            labels: {
                let mut m = BTreeMap::new();
                m.insert("key".to_string(), "value".to_string());
                m
            },
            system_prompt: Some("You are helpful.".to_string()),
        };
        customizer.after_create(&id, &sid, &ctx).await.unwrap();

        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/agent_customizer/after_create");
        assert_eq!(params["identity"].as_str().unwrap(), "agent:alpha");
        assert_eq!(params["session_id"].as_str().unwrap(), sid.to_string());
        assert_eq!(params["model"].as_str().unwrap(), "gpt-5");
    }

    // -----------------------------------------------------------------------
    // REQ-39: TopologyProvider bridge
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_identity_first_gateway_topology_provider_compute_edges() {
        let mock = Arc::new(MockBridge::new());
        let edges = vec![
            ManagedPeerEdge::new(
                AgentIdentity::parse("agent:alpha").unwrap(),
                AgentIdentity::parse("agent:beta").unwrap(),
            )
            .unwrap(),
        ];
        mock.set_response(
            "callback/topology_provider/compute_edges",
            Ok(serde_json::to_value(&edges).unwrap()),
        )
        .await;

        let provider = GatewayTopologyProvider::new(mock.clone());
        let ids = vec![
            AgentIdentity::parse("agent:alpha").unwrap(),
            AgentIdentity::parse("agent:beta").unwrap(),
        ];
        let roster_spec = DurableAgentSpec {
            identity: AgentIdentity::parse("agent:alpha").unwrap(),
            profile: meerkat_mob::ProfileName::from("default"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: vec![],
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        };
        let ctx = TopologyContext {
            roster: vec![roster_spec],
        };
        let result = provider.compute_edges(&ids, &ctx).await.unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].a().as_str(), "agent:alpha");
        assert_eq!(result[0].b().as_str(), "agent:beta");

        // Verify wire format
        let (_, params) = mock.last_call().await;
        let sent_ids = params["target_identities"].as_array().unwrap();
        assert_eq!(sent_ids[0].as_str().unwrap(), "agent:alpha");
        assert_eq!(sent_ids[1].as_str().unwrap(), "agent:beta");
        // context.roster should be serialized
        assert!(params["context"]["roster"].is_array());
    }

    #[tokio::test]
    async fn test_identity_first_gateway_topology_empty_edges() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/topology_provider/compute_edges", Ok(json!([])))
            .await;

        let provider = GatewayTopologyProvider::new(mock.clone());
        let ids = vec![AgentIdentity::parse("agent:solo").unwrap()];
        let ctx = TopologyContext { roster: vec![] };
        let result = provider.compute_edges(&ids, &ctx).await.unwrap();
        assert!(result.is_empty());
    }

    /// The runtime services of the identity runtime that serves `mob`, or
    /// of one that serves no mob.
    fn services_of(mob: Option<&crate::MobRuntime>) -> AgentRuntimeServices {
        mob.map(|mob| AgentRuntimeServices::new(mob.handle()))
            .unwrap_or_default()
    }

    /// The customizer bridge of the identity runtime that serves `mob`, or
    /// of one that serves no mob.
    fn customizer_bridge_of(
        mock: &Arc<MockBridge>,
        mob: Option<&crate::MobRuntime>,
    ) -> GatewayAgentCustomizer {
        GatewayAgentCustomizer::new(mock.clone()).with_runtime_services(services_of(mob))
    }

    /// The topology bridge of the identity runtime that serves `mob`, or of
    /// one that serves no mob.
    fn topology_bridge_of(
        mock: &Arc<MockBridge>,
        mob: Option<&crate::MobRuntime>,
    ) -> GatewayTopologyProvider {
        GatewayTopologyProvider::new(mock.clone()).with_runtime_services(services_of(mob))
    }

    fn created_context() -> SessionCreatedContext {
        SessionCreatedContext {
            model: "gpt-5.5".to_string(),
            labels: BTreeMap::new(),
            system_prompt: None,
        }
    }

    /// The params of one `after_create` callback of `customizer`.
    async fn after_create_params(
        mock: &Arc<MockBridge>,
        customizer: &GatewayAgentCustomizer,
    ) -> Value {
        mock.set_response("callback/agent_customizer/after_create", Ok(Value::Null))
            .await;
        customizer
            .after_create(
                &AgentIdentity::parse("agent:alpha").unwrap(),
                &meerkat_core::types::SessionId::new(),
                &created_context(),
            )
            .await
            .unwrap();
        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/agent_customizer/after_create");
        params
    }

    /// The params of one `compute_edges` callback of `provider`.
    async fn compute_edges_params(
        mock: &Arc<MockBridge>,
        provider: &GatewayTopologyProvider,
    ) -> Value {
        mock.set_response("callback/topology_provider/compute_edges", Ok(json!([])))
            .await;
        provider
            .compute_edges(
                &[AgentIdentity::parse("agent:alpha").unwrap()],
                &TopologyContext { roster: vec![] },
            )
            .await
            .unwrap();
        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/topology_provider/compute_edges");
        params
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_after_create_names_the_bridges_mob() {
        // The bridge of a mob's identity runtime names that mob on
        // `after_create`, beside the identity; the other members are as they
        // were.
        let _guard = NAMED_MOBS.lock().await;
        let dir = tempfile::tempdir().expect("fixture directory");
        let mob = mob_of("customize-scope-mob-a", &dir).await;
        let mock = Arc::new(MockBridge::new());
        let params = after_create_params(&mock, &customizer_bridge_of(&mock, Some(&mob))).await;
        assert_eq!(params["mob_id"], "customize-scope-mob-a");
        assert_eq!(
            members_of(&params),
            [
                "identity",
                "labels",
                "mob_id",
                "model",
                "session_id",
                "system_prompt"
            ]
        );
        assert_eq!(params["identity"], "agent:alpha");
        shutdown_mobs([mob]).await;
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizers_of_two_mobs_name_their_mob_after_create() {
        let _guard = NAMED_MOBS.lock().await;
        let dirs = [
            tempfile::tempdir().expect("fixture directory"),
            tempfile::tempdir().expect("fixture directory"),
        ];
        let mobs = [
            mob_of("customize-scope-mob-a", &dirs[0]).await,
            mob_of("customize-scope-mob-b", &dirs[1]).await,
        ];
        let mock = Arc::new(MockBridge::new());
        let mut named = Vec::new();
        for mob in &mobs {
            let customizer = customizer_bridge_of(&mock, Some(mob));
            named.push(after_create_params(&mock, &customizer).await["mob_id"].clone());
        }
        assert_eq!(
            named,
            [
                json!("customize-scope-mob-a"),
                json!("customize-scope-mob-b")
            ]
        );
        shutdown_mobs(mobs).await;
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_made_for_another_runtime_names_that_runtimes_mob()
     {
        // A gateway makes the bridge of each mob it hosts from its launch's
        // bridge: the one made for another mob's services names that mob on
        // `after_create`, and the launch's own keeps naming the launch mob.
        let _guard = NAMED_MOBS.lock().await;
        let dirs = [
            tempfile::tempdir().expect("fixture directory"),
            tempfile::tempdir().expect("fixture directory"),
        ];
        let mobs = [
            mob_of("customize-scope-mob-a", &dirs[0]).await,
            mob_of("customize-scope-mob-b", &dirs[1]).await,
        ];
        let mock = Arc::new(MockBridge::new());
        let of_the_launch = customizer_bridge_of(&mock, Some(&mobs[0]));
        let of_the_other = of_the_launch.for_runtime_services(services_of(Some(&mobs[1])));
        assert_eq!(
            after_create_params(&mock, &of_the_other).await["mob_id"],
            "customize-scope-mob-b"
        );
        assert_eq!(
            after_create_params(&mock, &of_the_launch).await["mob_id"],
            "customize-scope-mob-a"
        );
        // Made for a runtime that serves no mob, it names none.
        let of_none = of_the_launch.for_runtime_services(services_of(None));
        assert_eq!(
            members_of(&after_create_params(&mock, &of_none).await),
            ["identity", "labels", "model", "session_id", "system_prompt"]
        );
        shutdown_mobs(mobs).await;
    }

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_after_create_without_a_mob_names_none() {
        // A bridge that serves no mob: the callback has the five members it
        // had and no `mob_id`, neither a null nor an empty string.
        let mock = Arc::new(MockBridge::new());
        let params = after_create_params(&mock, &customizer_bridge_of(&mock, None)).await;
        assert_eq!(
            members_of(&params),
            ["identity", "labels", "model", "session_id", "system_prompt"]
        );
    }

    #[tokio::test]
    async fn test_identity_first_gateway_topology_provider_names_the_bridges_mob() {
        // The bridge of a mob's identity runtime names that mob on
        // `compute_edges`, beside the target identities and outside the
        // context object.
        let _guard = NAMED_MOBS.lock().await;
        let dir = tempfile::tempdir().expect("fixture directory");
        let mob = mob_of("customize-scope-mob-a", &dir).await;
        let mock = Arc::new(MockBridge::new());
        let params = compute_edges_params(&mock, &topology_bridge_of(&mock, Some(&mob))).await;
        assert_eq!(params["mob_id"], "customize-scope-mob-a");
        assert_eq!(
            members_of(&params),
            ["context", "mob_id", "target_identities"]
        );
        assert_eq!(members_of(&params["context"]), ["roster"]);
        assert_eq!(params["target_identities"], json!(["agent:alpha"]));
        shutdown_mobs([mob]).await;
    }

    #[tokio::test]
    async fn test_identity_first_gateway_topology_providers_of_two_mobs_name_their_own_mob() {
        let _guard = NAMED_MOBS.lock().await;
        let dirs = [
            tempfile::tempdir().expect("fixture directory"),
            tempfile::tempdir().expect("fixture directory"),
        ];
        let mobs = [
            mob_of("customize-scope-mob-a", &dirs[0]).await,
            mob_of("customize-scope-mob-b", &dirs[1]).await,
        ];
        let mock = Arc::new(MockBridge::new());
        let mut named = Vec::new();
        for mob in &mobs {
            let provider = topology_bridge_of(&mock, Some(mob));
            named.push(compute_edges_params(&mock, &provider).await["mob_id"].clone());
        }
        assert_eq!(
            named,
            [
                json!("customize-scope-mob-a"),
                json!("customize-scope-mob-b")
            ]
        );
        shutdown_mobs(mobs).await;
    }

    #[tokio::test]
    async fn test_identity_first_gateway_topology_provider_without_a_mob_names_none() {
        // A bridge that serves no mob: the callback has the two members it
        // had and no `mob_id`.
        let mock = Arc::new(MockBridge::new());
        let params = compute_edges_params(&mock, &topology_bridge_of(&mock, None)).await;
        assert_eq!(members_of(&params), ["context", "target_identities"]);
        assert_eq!(members_of(&params["context"]), ["roster"]);
    }

    // A mob whose id is the empty text names no mob: no request can address
    // it, and an SDK would read an empty `mob_id` as a mob of its own. The
    // bridge sends no such callback: it refuses, and the host is not asked.

    #[tokio::test]
    async fn test_identity_first_gateway_customizer_refuses_a_build_of_a_mob_whose_id_is_empty() {
        let _guard = EMPTY_ID_MOB.lock().await;
        let dir = tempfile::tempdir().expect("fixture directory");
        let mob = mob_of("", &dir).await;
        let mock = Arc::new(MockBridge::new());
        mock.set_response(
            "callback/agent_customizer/customize_build",
            Ok(serde_json::to_value(empty_draft()).unwrap()),
        )
        .await;
        let customizer = customizer_bridge_of(&mock, Some(&mob));
        let mut draft = empty_draft();
        let refused = customizer
            .customize_build(&alpha_context(Some(&mob)), &alpha_spec(), &mut draft)
            .await;
        let Err(CustomizerError::BuildFailed(reason)) = refused else {
            panic!("expected the build refused, got {refused:?}");
        };
        assert!(reason.contains("empty id"), "{reason}");
        assert_eq!(mock.call_count().await, 0, "the host was not asked");
        shutdown_mobs([mob]).await;
    }

    #[tokio::test]
    async fn test_identity_first_gateway_after_create_refuses_a_mob_whose_id_is_empty() {
        let _guard = EMPTY_ID_MOB.lock().await;
        let dir = tempfile::tempdir().expect("fixture directory");
        let mob = mob_of("", &dir).await;
        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/agent_customizer/after_create", Ok(Value::Null))
            .await;
        let refused = customizer_bridge_of(&mock, Some(&mob))
            .after_create(
                &AgentIdentity::parse("agent:alpha").unwrap(),
                &meerkat_core::types::SessionId::new(),
                &created_context(),
            )
            .await;
        let Err(CustomizerError::BuildFailed(reason)) = refused else {
            panic!("expected the callback refused, got {refused:?}");
        };
        assert!(reason.contains("empty id"), "{reason}");
        assert_eq!(mock.call_count().await, 0, "the host was not asked");
        shutdown_mobs([mob]).await;
    }

    #[tokio::test]
    async fn test_identity_first_gateway_topology_provider_refuses_a_mob_whose_id_is_empty() {
        let _guard = EMPTY_ID_MOB.lock().await;
        let dir = tempfile::tempdir().expect("fixture directory");
        let mob = mob_of("", &dir).await;
        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/topology_provider/compute_edges", Ok(json!([])))
            .await;
        let refused = topology_bridge_of(&mock, Some(&mob))
            .compute_edges(
                &[AgentIdentity::parse("agent:alpha").unwrap()],
                &TopologyContext { roster: vec![] },
            )
            .await;
        let Err(TopologyError::ProviderUnavailable(reason)) = refused else {
            panic!("expected the callback refused, got {refused:?}");
        };
        assert!(reason.contains("empty id"), "{reason}");
        assert_eq!(mock.call_count().await, 0, "the host was not asked");
        shutdown_mobs([mob]).await;
    }

    // -----------------------------------------------------------------------
    // Wire format round-trip tests (newtypes serialize correctly)
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_identity_first_gateway_newtype_wire_format() {
        // Verify that newtypes serialize to their expected wire representations
        // AgentIdentity → string
        let id = AgentIdentity::parse("triage:main").unwrap();
        let v = serde_json::to_value(&id).unwrap();
        assert_eq!(v.as_str().unwrap(), "triage:main");

        // FencingToken → integer
        let ft = FencingToken::new(42);
        let v = serde_json::to_value(ft).unwrap();
        assert_eq!(v.as_u64().unwrap(), 42);

        // CheckpointVersion → integer
        let cv = CheckpointVersion::new(7);
        let v = serde_json::to_value(cv).unwrap();
        assert_eq!(v.as_u64().unwrap(), 7);

        // ContinuityGeneration → integer
        let generation = ContinuityGeneration::new(3);
        let v = serde_json::to_value(generation).unwrap();
        assert_eq!(v.as_u64().unwrap(), 3);

        // LeaseGrant.ttl → integer milliseconds
        let grant = LeaseGrant {
            identity: id,
            fencing_token: ft,
            ttl: Duration::from_secs(15),
        };
        let v = serde_json::to_value(&grant).unwrap();
        assert_eq!(v["ttl"].as_u64().unwrap(), 15000);

        // SessionSnapshot → {"data": "<base64>"} per spec TYPE-22
        let snapshot = SessionSnapshot {
            data: b"hello world".to_vec(),
        };
        let v = serde_json::to_value(&snapshot).unwrap();
        assert!(v.is_object());
        assert!(v.get("data").and_then(|d| d.as_str()).is_some());
        let decoded: SessionSnapshot = serde_json::from_value(v).unwrap();
        assert_eq!(decoded.data, b"hello world");
    }

    /// Dispatch one call of a customizer's SDK tool through Core's fenced
    /// plan, as a run whose dispatch context is `context`, and return the
    /// params of the `callback/call_tool` it sent.
    async fn customizer_tool_call_params(
        context: &meerkat_core::ToolDispatchContext,
        arguments: &str,
    ) -> Value {
        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/call_tool", Ok(json!({"content": "ok"})))
            .await;
        let dispatcher: Arc<dyn AgentToolDispatcher> =
            Arc::new(GatewayCallbackToolDispatcher::new(
                Arc::new(mock.clone()),
                None,
                "customize-agent:alpha-0".to_string(),
                vec![ExternalToolDef {
                    name: "my_tool".to_string(),
                    description: "A custom tool".to_string(),
                    input_schema: json!({"type": "object"}),
                    artifact: None,
                }],
            ));
        let raw_args = serde_json::value::RawValue::from_string(arguments.to_string()).unwrap();
        let call = ToolCallView {
            id: "call-requester",
            name: "my_tool",
            args: &raw_args,
        };
        let plan = meerkat_core::resolve_tool_execution_plan_fenced(
            &dispatcher,
            call,
            context,
            &meerkat_core::ToolExecutionResolutionContext::new(
                meerkat_core::ToolDeadlineChain::new(vec![
                    meerkat_core::ToolDeadlineContributor::finite(
                        meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                        Duration::from_secs(30),
                    ),
                ])
                .unwrap(),
            ),
        )
        .unwrap();
        meerkat_core::dispatch_tool_execution_plan_fenced(&dispatcher, call, context, &plan)
            .await
            .unwrap();
        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/call_tool");
        params
    }

    fn person(subject: &str) -> meerkat_core::PrincipalRef {
        meerkat_core::PrincipalRef::in_domain(
            meerkat_core::PrincipalKind::Human,
            subject,
            meerkat_core::TrustDomainId::new("oidc-issuer:https://issuer.example").unwrap(),
        )
        .unwrap()
    }

    /// A customizer's SDK tool call names the original requester of the run
    /// it serves, typed, beside its routing scope; tool arguments that name a
    /// requester reach the host as arguments only, and a run without a
    /// requester sends none.
    #[tokio::test]
    async fn customizer_tool_callback_carries_the_run_requester() {
        let forged = r#"{"requester":{"principal":{"kind":"human","id":"mallory"}}}"#;
        let params = customizer_tool_call_params(
            &meerkat_core::ToolDispatchContext::default()
                .with_requester(Some(meerkat_core::TurnRequester::carried(person("alice")))),
            forged,
        )
        .await;
        assert_eq!(params["scope_id"], "customize-agent:alpha-0");
        assert_eq!(params["tool"], "my_tool");
        assert_eq!(
            params["requester"],
            json!({
                "principal": serde_json::to_value(person("alice")).unwrap(),
                "carried": true,
            }),
            "the call names the run's requester: {params}"
        );
        assert_eq!(
            params["arguments"],
            serde_json::from_str::<Value>(forged).unwrap(),
            "the arguments reach the host unchanged"
        );

        let without =
            customizer_tool_call_params(&meerkat_core::ToolDispatchContext::default(), forged)
                .await;
        assert!(
            without.get("requester").is_none(),
            "arguments never supply a requester the run lacks: {without}"
        );
    }

    /// A call outside a run's tool round has no dedupe key, and a
    /// customizer's SDK tool call then carries none: through the dispatch
    /// that has the call's context, and through the one that has none.
    #[tokio::test]
    async fn customizer_tool_callback_outside_a_round_carries_no_dedupe_key() {
        let with_context =
            customizer_tool_call_params(&meerkat_core::ToolDispatchContext::default(), "{}").await;
        assert!(
            with_context.get("dedupe_key").is_none(),
            "a context outside a round supplies no key: {with_context}"
        );

        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/call_tool", Ok(json!({"content": "ok"})))
            .await;
        let dispatcher = GatewayCallbackToolDispatcher::new(
            Arc::new(mock.clone()),
            None,
            "customize-agent:alpha-0".to_string(),
            vec![ExternalToolDef {
                name: "my_tool".to_string(),
                description: "A custom tool".to_string(),
                input_schema: json!({"type": "object"}),
                artifact: None,
            }],
        );
        let raw_args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        AgentToolDispatcher::dispatch(
            &dispatcher,
            ToolCallView {
                id: "call-outside-a-round",
                name: "my_tool",
                args: &raw_args,
            },
        )
        .await
        .unwrap();
        let (method, without_context) = mock.last_call().await;
        assert_eq!(method, "callback/call_tool");
        assert!(
            without_context.get("dedupe_key").is_none(),
            "a call dispatched without a context has no key: {without_context}"
        );
    }

    /// The key Core makes for the call `id` of `my_tool` with `arguments` in
    /// round 3 of a run.
    fn dedupe_key_of(
        id: &str,
        arguments: &serde_json::value::RawValue,
    ) -> meerkat_core::ToolCallDedupeKey {
        meerkat_core::ToolCallDedupeKey::new(
            meerkat_core::RunId::new(),
            3,
            id,
            "my_tool",
            arguments,
        )
        .unwrap()
    }

    /// The params of a `callback/call_tool` carry the dedupe key they are
    /// handed, as Core writes it, and no `dedupe_key` member when they are
    /// handed none. Arguments that name a `dedupe_key` reach the host as
    /// arguments only.
    #[test]
    fn call_tool_params_carry_the_dedupe_key_they_are_handed() {
        let forged = r#"{"dedupe_key":{"run_id":"forged","round":9,"call_id":"forged","call_digest":"forged"}}"#;
        let raw_args = serde_json::value::RawValue::from_string(forged.to_string()).unwrap();
        let call = ToolCallView {
            id: "call-keyed",
            name: "my_tool",
            args: &raw_args,
        };
        let key = dedupe_key_of(call.id, call.args);

        let keyed =
            callback_call_tool_params("customize-agent:alpha-0", call, None, Some(&key)).unwrap();
        assert_eq!(
            keyed["dedupe_key"],
            serde_json::to_value(&key).unwrap(),
            "the request carries the key unchanged: {keyed}"
        );
        assert_eq!(
            keyed["dedupe_key"]["run_id"],
            serde_json::to_value(&key.run_id).unwrap()
        );
        assert_eq!(keyed["dedupe_key"]["round"], 3);
        assert_eq!(keyed["dedupe_key"]["call_id"], "call-keyed");
        assert_eq!(
            keyed["dedupe_key"]["call_digest"],
            json!(meerkat_core::tool_call_digest("my_tool", &raw_args).unwrap())
        );
        assert_eq!(
            keyed["arguments"],
            serde_json::from_str::<Value>(forged).unwrap(),
            "the arguments reach the host unchanged"
        );

        let unkeyed =
            callback_call_tool_params("customize-agent:alpha-0", call, None, None).unwrap();
        assert!(
            unkeyed.get("dedupe_key").is_none(),
            "arguments never supply a key the call lacks: {unkeyed}"
        );
        assert_eq!(
            unkeyed["arguments"],
            serde_json::from_str::<Value>(forged).unwrap()
        );
    }

    /// A customizer's SDK tool call carries the dedupe key its dispatch
    /// hands it, unchanged. The dispatch entries that have the run's context
    /// take the key from it; a context inside a round is made by an agent's
    /// run only, so the rows of a real gateway show that wiring.
    #[tokio::test]
    async fn customizer_tool_callback_carries_the_dedupe_key_it_is_handed() {
        let mock = Arc::new(MockBridge::new());
        mock.set_response("callback/call_tool", Ok(json!({"content": "ok"})))
            .await;
        let dispatcher = GatewayCallbackToolDispatcher::new(
            Arc::new(mock.clone()),
            None,
            "customize-agent:alpha-0".to_string(),
            vec![ExternalToolDef {
                name: "my_tool".to_string(),
                description: "A custom tool".to_string(),
                input_schema: json!({"type": "object"}),
                artifact: None,
            }],
        );
        let raw_args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "call-keyed",
            name: "my_tool",
            args: &raw_args,
        };
        let key = dedupe_key_of(call.id, call.args);
        dispatcher
            .call_tool(
                call,
                None,
                Some(key.clone()),
                crate::host_tool_call::HostToolCallBounds::of_limit(None),
            )
            .await
            .unwrap();
        let (method, params) = mock.last_call().await;
        assert_eq!(method, "callback/call_tool");
        assert_eq!(
            params["dedupe_key"],
            serde_json::to_value(&key).unwrap(),
            "the request carries the key unchanged: {params}"
        );
    }
}
