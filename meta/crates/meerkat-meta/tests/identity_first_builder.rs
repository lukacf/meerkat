#![allow(
    clippy::all,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    unused_imports,
    redundant_semicolons,
    clippy::redundant_clone
)]
//! Tests for identity-first builder validation (Phase 1, Tasks 1.12–1.15).

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::StopReason;
use meerkat_meta::identity_first::contracts::{
    AgentCustomizer, ContinuityStore, LeaseProvider, RosterProvider, TopologyProvider,
};
use meerkat_meta::identity_first::{
    AgentAddressability, AgentBuildContext, AgentBuildDraft, AgentIdentity, AgentRuntimeServices,
    BridgeDelivery, BridgeError, CheckpointVersion, ContinuityFailure, ContinuityFailureKind,
    ContinuityGeneration, ContinuityRecord, ContinuityResolveState, ContinuityStoreError,
    CustomizerError, DurabilityPolicy, DurableAgentSpec, FencingToken, IdentityBootstrapState,
    IdentityFirstRuntimeContext, IdentityLifecycleState, IdentityRuntime, IdentityRuntimeConfig,
    LeaseAcquireResult, LeaseError, LeaseGrant, LeaseRenewResult, LocalContinuityStore,
    LocalLeaseProvider, ManagedPeerEdge, MemberInspection, RestoreOutcome, ResumeSessionOutcome,
    RosterContext, RosterError, SessionBridge, SessionSnapshot, TopologyContext, TopologyError,
    restore_flow,
};
use meerkat_meta::unified_runtime::{IdentityBootstrapMode, UnifiedRuntimeBuilder};
use meerkat_meta::{
    AgentDiscoverySpec, AgentMemoryConfig, AllowAllConsoleVisibilityPolicy,
    ConsoleRuntimeRegistration, ConsoleVisibility, Discovery, JsonRpcResponse,
    MetaConsoleAggregator, NewAgentMemory, handle_unified_rpc_json,
};
use serde_json::json;

#[path = "support/core_members.rs"]
mod core_members;

use core_members::CoreMembers;

/// Per-test mob id counter: 0.8.23's fail-closed in-proc registration
/// means concurrently running tests must not share a supervisor route.
static NEXT_TEST_MOB_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// ---------------------------------------------------------------------------
// Minimal mock implementations for builder testing
// ---------------------------------------------------------------------------

struct StubContinuityStore;

struct StaticDiscovery {
    specs: Vec<AgentDiscoverySpec>,
}

impl Discovery for StaticDiscovery {
    fn discover(
        &self,
        _context: serde_json::Value,
    ) -> Pin<Box<dyn Future<Output = Vec<AgentDiscoverySpec>> + Send + '_>> {
        let specs = self.specs.clone();
        Box::pin(async move { specs })
    }
}

/// A customizer whose builds are counted and each wait for a permit; the
/// build of `failing_identity` fails once it is let through.
///
/// With `seated` set, an identity's first build (the draft its seat records
/// during the roster pass) passes at once, uncounted, and only its later
/// builds (the ones Core's materialization of the member asks for) are
/// counted, gated and failed.
struct GatedCustomizer {
    entered: AtomicUsize,
    permits: Arc<tokio::sync::Semaphore>,
    failing_identity: Option<AgentIdentity>,
    seated: Option<Mutex<std::collections::BTreeSet<AgentIdentity>>>,
}

#[async_trait]
impl AgentCustomizer for GatedCustomizer {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), CustomizerError> {
        if let Some(seated) = &self.seated {
            let seat_build = seated.lock().unwrap().insert(spec.identity.clone());
            if seat_build {
                return Ok(());
            }
        }
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.permits
            .acquire()
            .await
            .expect("test semaphore remains open")
            .forget();
        if self.failing_identity.as_ref() == Some(&spec.identity) {
            return Err(CustomizerError::BuildFailed("injected warm failure".into()));
        }
        Ok(())
    }
}

#[async_trait]
impl ContinuityStore for StubContinuityStore {
    // The trait requires an explicit answer: a double that stayed
    // silent used to assert an authoritative "no record" while
    // meaning "I was never taught to answer", which is how a fix
    // goes inert with every test still green.
    async fn resolve_record_by_session(
        &self,
        _session_id: &meerkat_core::types::SessionId,
    ) -> Result<
        Option<(
            meerkat_meta::identity_first::ContinuityRecord,
            meerkat_meta::identity_first::FencingToken,
            meerkat_meta::identity_first::CheckpointVersion,
        )>,
        meerkat_meta::identity_first::ContinuityStoreError,
    > {
        Ok(None)
    }

    async fn resolve_many(
        &self,
        identities: &[AgentIdentity],
    ) -> Result<BTreeMap<AgentIdentity, ContinuityResolveState>, ContinuityStoreError> {
        Ok(identities
            .iter()
            .map(|id| (id.clone(), ContinuityResolveState::Uninitialized))
            .collect())
    }
    async fn load_session_snapshot(
        &self,
        _sid: &meerkat_core::types::SessionId,
    ) -> Result<Option<SessionSnapshot>, ContinuityStoreError> {
        Ok(None)
    }
    async fn save_session_snapshot(
        &self,
        _identity: &AgentIdentity,
        _sid: &meerkat_core::types::SessionId,
        _gen: ContinuityGeneration,
        _ver: CheckpointVersion,
        _ft: FencingToken,
        _snap: &SessionSnapshot,
    ) -> Result<(), ContinuityStoreError> {
        Ok(())
    }
    async fn upsert_continuity_record(
        &self,
        _record: &ContinuityRecord,
        _ft: FencingToken,
    ) -> Result<(), ContinuityStoreError> {
        Ok(())
    }
    async fn delete_continuity_record(
        &self,
        _identity: &AgentIdentity,
        _ft: FencingToken,
    ) -> Result<(), ContinuityStoreError> {
        Ok(())
    }
    /// Test double: deliberately whole-snapshot only.
    fn as_incremental_sessions(
        &self,
    ) -> Option<
        std::sync::Arc<dyn meerkat_meta::identity_first::contracts::ContinuityIncrementalSessions>,
    > {
        None
    }
}

struct CountingReadyContinuityStore {
    records: BTreeMap<AgentIdentity, ContinuityRecord>,
    snapshot: Option<SessionSnapshot>,
    load_snapshot_calls: AtomicUsize,
    upsert_calls: AtomicUsize,
}

impl CountingReadyContinuityStore {
    fn new(records: BTreeMap<AgentIdentity, ContinuityRecord>) -> Self {
        Self {
            records,
            snapshot: None,
            load_snapshot_calls: AtomicUsize::new(0),
            upsert_calls: AtomicUsize::new(0),
        }
    }

    fn with_snapshot(mut self, snapshot: SessionSnapshot) -> Self {
        self.snapshot = Some(snapshot);
        self
    }

    fn load_snapshot_calls(&self) -> usize {
        self.load_snapshot_calls.load(Ordering::SeqCst)
    }

    fn upsert_calls(&self) -> usize {
        self.upsert_calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ContinuityStore for CountingReadyContinuityStore {
    // The trait requires an explicit answer: a double that stayed
    // silent used to assert an authoritative "no record" while
    // meaning "I was never taught to answer", which is how a fix
    // goes inert with every test still green.
    async fn resolve_record_by_session(
        &self,
        _session_id: &meerkat_core::types::SessionId,
    ) -> Result<
        Option<(
            meerkat_meta::identity_first::ContinuityRecord,
            meerkat_meta::identity_first::FencingToken,
            meerkat_meta::identity_first::CheckpointVersion,
        )>,
        meerkat_meta::identity_first::ContinuityStoreError,
    > {
        Ok(None)
    }

    async fn resolve_many(
        &self,
        identities: &[AgentIdentity],
    ) -> Result<BTreeMap<AgentIdentity, ContinuityResolveState>, ContinuityStoreError> {
        Ok(identities
            .iter()
            .map(|id| {
                let state = self
                    .records
                    .get(id)
                    .cloned()
                    .map(|record| ContinuityResolveState::Ready { record })
                    .unwrap_or(ContinuityResolveState::Uninitialized);
                (id.clone(), state)
            })
            .collect())
    }

    async fn load_session_snapshot(
        &self,
        _sid: &meerkat_core::types::SessionId,
    ) -> Result<Option<SessionSnapshot>, ContinuityStoreError> {
        self.load_snapshot_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.snapshot.clone())
    }

    async fn save_session_snapshot(
        &self,
        _identity: &AgentIdentity,
        _sid: &meerkat_core::types::SessionId,
        _gen: ContinuityGeneration,
        _ver: CheckpointVersion,
        _ft: FencingToken,
        _snap: &SessionSnapshot,
    ) -> Result<(), ContinuityStoreError> {
        Ok(())
    }

    async fn upsert_continuity_record(
        &self,
        _record: &ContinuityRecord,
        _ft: FencingToken,
    ) -> Result<(), ContinuityStoreError> {
        self.upsert_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn delete_continuity_record(
        &self,
        _identity: &AgentIdentity,
        _ft: FencingToken,
    ) -> Result<(), ContinuityStoreError> {
        Ok(())
    }
    /// Test double: deliberately whole-snapshot only.
    fn as_incremental_sessions(
        &self,
    ) -> Option<
        std::sync::Arc<dyn meerkat_meta::identity_first::contracts::ContinuityIncrementalSessions>,
    > {
        None
    }
}

struct StubLeaseProvider;

#[async_trait]
impl LeaseProvider for StubLeaseProvider {
    async fn acquire_leases(
        &self,
        identities: &[AgentIdentity],
        _instance: &str,
    ) -> Result<BTreeMap<AgentIdentity, LeaseAcquireResult>, LeaseError> {
        Ok(identities
            .iter()
            .map(|id| {
                (
                    id.clone(),
                    LeaseAcquireResult::Acquired(LeaseGrant {
                        identity: id.clone(),
                        fencing_token: FencingToken::new(1),
                        ttl: Duration::from_secs(30),
                    }),
                )
            })
            .collect())
    }
    async fn renew_leases(
        &self,
        _grants: &[LeaseGrant],
    ) -> Result<BTreeMap<AgentIdentity, LeaseRenewResult>, LeaseError> {
        Ok(BTreeMap::new())
    }
    async fn release_leases(&self, _grants: &[LeaseGrant]) -> Result<(), LeaseError> {
        Ok(())
    }
}

/// Stub bridge that records the session id each seat or resume is handed.
///
/// A bridge seats or resumes the durable Core session by id; it is never
/// handed the continuity payload. Core holds what the stub's seats, creates
/// and resumes committed, and the roster compile reads Core's durable
/// identity members from there.
struct RecordingResumeBridge {
    resumed_session: Mutex<Option<meerkat_core::types::SessionId>>,
    core: core_members::CoreMembers,
}

impl RecordingResumeBridge {
    fn new() -> Self {
        Self {
            resumed_session: Mutex::new(None),
            core: core_members::CoreMembers::default(),
        }
    }

    fn resumed_session(&self) -> Option<meerkat_core::types::SessionId> {
        self.resumed_session.lock().unwrap().clone()
    }
}

#[async_trait]
impl SessionBridge for RecordingResumeBridge {
    async fn create_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
    ) -> Result<meerkat_meta::identity_first::MemberRuntimeBinding, BridgeError> {
        let agent_runtime_id =
            meerkat_meta::identity_first::AgentRuntimeId::parse(&format!("rt:{identity}:0"))
                .map_err(|error| BridgeError::Mob(error.to_string()))?;
        let session_id = &meerkat_core::types::SessionId::new();
        let binding = meerkat_meta::identity_first::MemberRuntimeBinding {
            agent_runtime_id,
            session_id: Some(session_id.clone()),
        };
        self.core.bind(identity, &binding, &spec.profile);
        Ok(binding)
    }

    async fn resume_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
        session_id: &meerkat_core::types::SessionId,
        _resume_from_role: Option<&meerkat_mob::ProfileName>,
    ) -> Result<ResumeSessionOutcome, BridgeError> {
        let agent_runtime_id =
            meerkat_meta::identity_first::AgentRuntimeId::parse(&format!("rt:{identity}:0"))
                .map_err(|error| BridgeError::Mob(error.to_string()))?;
        *self.resumed_session.lock().unwrap() = Some(session_id.clone());
        self.core.bind(
            identity,
            &meerkat_meta::identity_first::MemberRuntimeBinding {
                agent_runtime_id: agent_runtime_id.clone(),
                session_id: Some(session_id.clone()),
            },
            &spec.profile,
        );
        Ok(ResumeSessionOutcome::Resumed {
            session_id: session_id.clone(),
            agent_runtime_id,
        })
    }

    /// Core seats each identity at the generation after its last binding,
    /// on the session the request names (recorded as the session the bridge
    /// was handed) or on a fresh one.
    async fn seat_dormant_members(
        &self,
        requests: Vec<meerkat_meta::identity_first::bridge::DormantSeatRequest>,
    ) -> Result<
        Vec<(
            AgentIdentity,
            meerkat_meta::identity_first::bridge::DormantSeatResult,
        )>,
        BridgeError,
    > {
        let mut seated = Vec::with_capacity(requests.len());
        for request in requests {
            let session_id = match request.session {
                Some(session_id) => {
                    *self.resumed_session.lock().unwrap() = Some(session_id.clone());
                    session_id
                }
                None => meerkat_core::types::SessionId::new(),
            };
            let generation = self
                .core
                .last_member_binding(&request.identity)?
                .map_or(0, |binding| binding.generation().get() + 1);
            self.core.bind_live(
                &request.identity,
                &request.spec.profile,
                generation,
                Some(session_id.clone()),
            );
            seated.push((
                request.identity,
                meerkat_meta::identity_first::bridge::DormantSeatResult::Seated { session_id },
            ));
        }
        Ok(seated)
    }

    async fn deliver_admitted(
        &self,
        _runtime_id: &meerkat_meta::identity_first::AgentRuntimeId,
        _delivery: BridgeDelivery,
    ) -> Result<meerkat_core::types::SessionId, BridgeError> {
        Err(BridgeError::Mob("delivery not used in this test".into()))
    }

    async fn checkpoint_session(
        &self,
        _runtime_id: &meerkat_meta::identity_first::AgentRuntimeId,
        _session_id: &meerkat_core::types::SessionId,
    ) -> Result<SessionSnapshot, BridgeError> {
        Err(BridgeError::Mob("checkpoint not used in this test".into()))
    }

    async fn retire_member(
        &self,
        runtime_id: &meerkat_meta::identity_first::AgentRuntimeId,
    ) -> Result<(), BridgeError> {
        self.core.retire(runtime_id);
        Ok(())
    }

    async fn inspect_member(
        &self,
        _runtime_id: &meerkat_meta::identity_first::AgentRuntimeId,
    ) -> Result<MemberInspection, BridgeError> {
        Err(BridgeError::Mob("inspection not used in this test".into()))
    }

    async fn live_member(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_meta::identity_first::MemberRuntimeBinding>, BridgeError> {
        self.core.live_member(identity)
    }

    async fn live_member_scope(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_mob::MemberDeliveryScope>, BridgeError> {
        self.core.live_member_scope(identity)
    }

    async fn ensure_member_live(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_meta::identity_first::MemberRuntimeBinding>, BridgeError> {
        self.core.live_member(identity)
    }

    async fn last_member_binding(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_mob::MemberBinding>, BridgeError> {
        self.core.last_member_binding(identity)
    }

    async fn member_binding_history(
        &self,
    ) -> Result<meerkat_mob::MemberBindingHistory, BridgeError> {
        self.core.history()
    }

    async fn identity_entry(
        &self,
        identity: &meerkat_meta::identity_first::AgentIdentity,
    ) -> Result<
        meerkat_meta::identity_first::CoreIdentityEntry,
        meerkat_meta::identity_first::BridgeError,
    > {
        Ok(self.core.identity_entry(identity))
    }

    async fn identity_management(
        &self,
        _identity: &AgentIdentity,
    ) -> Result<meerkat_mob::MemberIdentityManagement, BridgeError> {
        Ok(meerkat_mob::MemberIdentityManagement::CommandDriven)
    }

    async fn durable_identity_members(
        &self,
    ) -> Result<Vec<meerkat_mob::MemberBinding>, BridgeError> {
        self.core.durable_identity_members()
    }

    async fn apply_declared_roster(
        &self,
        roster: meerkat_meta::identity_first::DeclaredRosterRequest,
    ) -> Result<
        meerkat_meta::identity_first::DeclaredRosterAnswer,
        meerkat_meta::identity_first::BridgeError,
    > {
        apply_through_own_seats(self, &roster).await
    }
}

/// Core's declared apply as these doubles answer it, through their own
/// seat: an identity Core holds live keeps its member; for any other, a
/// declaration of its facts only answers `BuildRequired` (Meta declares it
/// again with its composed build), and one with its build is seated Dormant
/// on its first-boot `Resume` request's session, its last binding's session,
/// or a fresh one.
async fn apply_through_own_seats(
    bridge: &dyn SessionBridge,
    roster: &meerkat_meta::identity_first::DeclaredRosterRequest,
) -> Result<meerkat_meta::identity_first::DeclaredRosterAnswer, BridgeError> {
    use meerkat_meta::identity_first::bridge::{DormantSeatRequest, DormantSeatResult};
    use meerkat_meta::identity_first::{DeclaredIdentityAnswer, DeclaredIdentityBuild};

    let mut answer = meerkat_meta::identity_first::DeclaredRosterAnswer::kept_for(roster);
    let mut requests = Vec::new();
    for declared in &roster.identities {
        let identity = &declared.spec.identity;
        if bridge.live_member(identity).await?.is_some() {
            continue;
        }
        let draft = match &declared.build {
            DeclaredIdentityBuild::Composed(draft) => draft.clone(),
            // Facts only: Core asks for the composed build.
            _ => {
                answer
                    .identities
                    .insert(identity.clone(), DeclaredIdentityAnswer::BuildRequired);
                continue;
            }
        };
        let session = match roster.first_boot_requests.get(identity) {
            Some(meerkat_mob::FirstBootRequest::Resume { session_id }) => Some(session_id.clone()),
            _ => bridge
                .last_member_binding(identity)
                .await?
                .and_then(|binding| binding.session_id().cloned()),
        };
        requests.push(DormantSeatRequest {
            identity: identity.clone(),
            spec: declared.spec.clone(),
            draft,
            session,
            resume_from_role: None,
        });
    }
    if requests.is_empty() {
        return Ok(answer);
    }
    for (identity, result) in bridge.seat_dormant_members(requests).await? {
        if let DormantSeatResult::Seated { session_id } = result {
            answer.identities.insert(
                identity,
                DeclaredIdentityAnswer::Seated {
                    session_id,
                    history_unavailable: None,
                },
            );
        }
    }
    Ok(answer)
}

#[derive(Clone)]
struct StubRosterProvider {
    specs: Arc<tokio::sync::Mutex<Vec<DurableAgentSpec>>>,
}

impl StubRosterProvider {
    fn new(specs: Vec<DurableAgentSpec>) -> Self {
        Self {
            specs: Arc::new(tokio::sync::Mutex::new(specs)),
        }
    }

    async fn set(&self, specs: Vec<DurableAgentSpec>) {
        *self.specs.lock().await = specs;
    }
}

#[async_trait]
impl RosterProvider for StubRosterProvider {
    async fn roster(&self, _context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        Ok(self.specs.lock().await.clone())
    }
}

struct GatedRosterProvider {
    specs: Vec<DurableAgentSpec>,
    entered: AtomicUsize,
    permits: Arc<tokio::sync::Semaphore>,
}

struct FailAfterFirstRosterProvider {
    specs: Vec<DurableAgentSpec>,
    calls: AtomicUsize,
}

#[async_trait]
impl RosterProvider for FailAfterFirstRosterProvider {
    async fn roster(&self, _context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(self.specs.clone())
        } else {
            Err(RosterError::ProviderUnavailable(
                "injected reconcile failure".to_string(),
            ))
        }
    }
}

#[async_trait]
impl RosterProvider for GatedRosterProvider {
    async fn roster(&self, _context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.permits
            .acquire()
            .await
            .expect("test roster gate remains open")
            .forget();
        Ok(self.specs.clone())
    }
}

#[derive(Clone)]
struct MobDefinitionRequiredRosterProvider {
    specs: Arc<tokio::sync::Mutex<Vec<DurableAgentSpec>>>,
    missing_definition_calls: Arc<AtomicUsize>,
}

impl MobDefinitionRequiredRosterProvider {
    fn new(specs: Vec<DurableAgentSpec>) -> Self {
        Self {
            specs: Arc::new(tokio::sync::Mutex::new(specs)),
            missing_definition_calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    async fn set(&self, specs: Vec<DurableAgentSpec>) {
        *self.specs.lock().await = specs;
    }

    fn missing_definition_calls(&self) -> usize {
        self.missing_definition_calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl RosterProvider for MobDefinitionRequiredRosterProvider {
    async fn roster(&self, context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        if context.mob_definition.is_none() {
            self.missing_definition_calls.fetch_add(1, Ordering::SeqCst);
            return Err(RosterError::ProviderUnavailable(
                "mob definition required".to_string(),
            ));
        }
        Ok(self.specs.lock().await.clone())
    }
}

struct StubTopologyProvider {
    edges: Arc<tokio::sync::Mutex<Vec<ManagedPeerEdge>>>,
}

struct GatedTopologyProvider {
    entered: AtomicUsize,
    permits: Arc<tokio::sync::Semaphore>,
}

struct SlowTurnClient {
    delay: Duration,
}

impl LlmClient for SlowTurnClient {
    fn stream<'a>(
        &'a self,
        _request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let delay = self.delay;
        Box::pin(async_stream::stream! {
            tokio::time::sleep(delay).await;
            yield Ok(LlmEvent::TextDelta {
                delta: "slow ok".to_string(),
                meta: None,
            });
            yield Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            });
        })
    }

    // meerkat 0.7: LlmClient::provider returns the typed Provider.
    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

#[async_trait]
impl TopologyProvider for StubTopologyProvider {
    async fn compute_edges(
        &self,
        _target_identities: &[AgentIdentity],
        _context: &TopologyContext,
    ) -> Result<Vec<ManagedPeerEdge>, TopologyError> {
        Ok(self.edges.lock().await.clone())
    }
}

#[async_trait]
impl TopologyProvider for GatedTopologyProvider {
    async fn compute_edges(
        &self,
        _target_identities: &[AgentIdentity],
        _context: &TopologyContext,
    ) -> Result<Vec<ManagedPeerEdge>, TopologyError> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.permits
            .acquire()
            .await
            .expect("test topology gate remains open")
            .forget();
        Ok(Vec::new())
    }
}

fn unique_builder_mob_id() -> String {
    format!(
        "identity-builder-test-{}",
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// Stable-id variant for tests that build the SAME mob twice (persistent
/// state reuse, continuity resume): the topology authority and continuity
/// records are keyed by mob id, so both builds must agree on it.
fn test_definition_with_id(mob_id: &str) -> meerkat_mob::MobDefinition {
    meerkat_mob::MobDefinition::from_toml(&test_definition_toml(mob_id))
        .expect("test definition should parse")
}

/// The TOML [`test_definition_with_id`] parses.
fn test_definition_toml(mob_id: &str) -> String {
    format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.default]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.default.tools]
comms = true
"#
    )
}

fn test_definition() -> meerkat_mob::MobDefinition {
    test_definition_with_id(&unique_builder_mob_id())
}

fn review_flow_definition() -> meerkat_mob::MobDefinition {
    meerkat_mob::MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "identity-builder-flow-test-{}"

[profiles.default]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.default.tools]
comms = true

[flows.review_cycle]
description = "Ops-shaped review flow"

[flows.review_cycle.steps.review]
role = "default"
message = "run review cycle"
"#,
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
    .unwrap()
}

fn domain_security_definition() -> meerkat_mob::MobDefinition {
    meerkat_mob::MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "identity-builder-reset-reprofile-test-{}"

[profiles.domain]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.domain.tools]
comms = true

[profiles.security]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.security.tools]
comms = true
shell = true
"#,
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
    .unwrap()
}

fn durable_spec(identity: &str) -> DurableAgentSpec {
    durable_spec_with_profile(identity, "default")
}

fn durable_spec_with_profile(identity: &str, profile: &str) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: AgentIdentity::parse(identity).unwrap(),
        profile: meerkat_mob::ProfileName::from(profile),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: Some(meerkat_mob::MobRuntimeMode::TurnDriven),
        backend: None,
        binding: None,
        placement: None,
    }
}

fn continuity_record(identity: &str) -> ContinuityRecord {
    ContinuityRecord {
        identity: AgentIdentity::parse(identity).unwrap(),
        agent_runtime_id: meerkat_meta::identity_first::AgentRuntimeId::parse(&format!(
            "rt:{identity}:0"
        ))
        .unwrap(),
        session_id: meerkat_core::types::SessionId::new(),
        generation: ContinuityGeneration::new(0),
        checkpoint_version: CheckpointVersion::new(1),
    }
}

/// Helper: assert builder.build() returns Err and the error message contains the given substring.
async fn assert_build_err_contains(builder: UnifiedRuntimeBuilder, expected: &str) {
    match Box::pin(builder.build()).await {
        Err(e) => {
            let msg = e.to_string();
            assert!(
                msg.contains(expected),
                "expected error containing {expected:?}, got: {msg}"
            );
        }
        Ok(_) => panic!("expected builder error containing {expected:?}, but build succeeded"),
    }
}

/// Helper: assert builder.build() returns Err and the error message does NOT contain either substring.
async fn assert_build_err_not_contains(builder: UnifiedRuntimeBuilder, not_a: &str, not_b: &str) {
    match Box::pin(builder.build()).await {
        Err(e) => {
            let msg = e.to_string();
            assert!(
                !msg.contains(not_a) && !msg.contains(not_b),
                "expected error NOT containing {not_a:?} or {not_b:?}, got: {msg}"
            );
        }
        Ok(_) => {
            // If it somehow succeeded, that's fine for this assertion
            // (the point was that it shouldn't fail with conflicting config)
        }
    }
}

// ===========================================================================
// Task 1.12 (re-scoped by the M4 REQ-23 lift): persistent_state may coexist
// with a COMPLETE external continuity/lease pair (the external substrate
// stays the identity and session authority); the genuinely contradictory
// combos keep typed errors — half a substrate, or two path roots.
// ===========================================================================

#[tokio::test]
async fn identity_first_builder_persistent_state_rejects_half_an_external_substrate() {
    let builder = UnifiedRuntimeBuilder::default()
        .persistent_state("/tmp/test-state")
        .continuity_store(Arc::new(StubContinuityStore));
    Box::pin(assert_build_err_contains(
        builder,
        "must be supplied together",
    ))
    .await;

    let builder = UnifiedRuntimeBuilder::default()
        .persistent_state("/tmp/test-state")
        .lease_provider(Arc::new(StubLeaseProvider));
    Box::pin(assert_build_err_contains(
        builder,
        "must be supplied together",
    ))
    .await;
}

/// The REQ-23 lift: a complete external pair + persistent_state composes
/// (no conflict error); the build proceeds to the ordinary
/// missing-definition failure.
#[tokio::test]
async fn identity_first_builder_persistent_state_coexists_with_external_pair() {
    let tmp = tempfile::tempdir().unwrap();
    let builder = UnifiedRuntimeBuilder::default()
        .persistent_state(tmp.path())
        .continuity_store(Arc::new(StubContinuityStore))
        .lease_provider(Arc::new(StubLeaseProvider))
        .roster_provider(Arc::new(StubRosterProvider::new(vec![])));
    Box::pin(assert_build_err_not_contains(
        builder,
        "mutually exclusive",
        "must be supplied together",
    ))
    .await;
}

#[tokio::test]
async fn identity_first_builder_persistent_state_conflicts_with_scratch_dir() {
    let builder = UnifiedRuntimeBuilder::default()
        .persistent_state("/tmp/test-state")
        .scratch_dir("/tmp/test-scratch");
    Box::pin(assert_build_err_contains(builder, "mutually exclusive")).await;
}

// ===========================================================================
// Task 1.13: Builder external path requires all three (REQ-24)
// ===========================================================================

#[tokio::test]
async fn identity_first_builder_external_path_missing_lease_and_scratch() {
    let builder = UnifiedRuntimeBuilder::default().continuity_store(Arc::new(StubContinuityStore));
    Box::pin(assert_build_err_contains(builder, "lease_provider")).await;
}

#[tokio::test]
async fn identity_first_builder_external_path_missing_continuity_store() {
    let builder = UnifiedRuntimeBuilder::default()
        .lease_provider(Arc::new(StubLeaseProvider))
        .scratch_dir("/tmp/test-scratch");
    Box::pin(assert_build_err_contains(builder, "continuity_store")).await;
}

#[tokio::test]
async fn identity_first_builder_external_path_missing_scratch_dir() {
    let builder = UnifiedRuntimeBuilder::default()
        .continuity_store(Arc::new(StubContinuityStore))
        .lease_provider(Arc::new(StubLeaseProvider));
    Box::pin(assert_build_err_contains(builder, "scratch_dir")).await;
}

#[tokio::test]
async fn identity_first_builder_identity_first_optional_setters_require_core_providers() {
    let builder = UnifiedRuntimeBuilder::default()
        .topology_provider(Arc::new(StubTopologyProvider {
            edges: Arc::new(tokio::sync::Mutex::new(Vec::new())),
        }))
        .identity_runtime_instance_id("builder-test");
    Box::pin(assert_build_err_contains(builder, "roster_provider")).await;
}

#[tokio::test]
async fn identity_first_builder_blob_store_accepted_with_persistent_state() {
    // blob_store should be accepted alongside persistent_state without
    // triggering a conflict error. The build will fail later (missing definition).
    let tmp = tempfile::tempdir().unwrap();
    let builder = UnifiedRuntimeBuilder::default()
        .persistent_state(tmp.path())
        .blob_store(Arc::new(meerkat_store::FsBlobStore::new(
            tmp.path().join("blobs"),
        )));
    Box::pin(assert_build_err_not_contains(
        builder,
        "mutually exclusive",
        "conflicting",
    ))
    .await;
}

#[tokio::test]
async fn identity_first_builder_blob_store_accepted_with_external_path() {
    let tmp = tempfile::tempdir().unwrap();
    let builder = UnifiedRuntimeBuilder::default()
        .continuity_store(Arc::new(StubContinuityStore))
        .lease_provider(Arc::new(StubLeaseProvider))
        .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
        .scratch_dir(tmp.path())
        .ephemeral_runtime_store(true)
        .blob_store(Arc::new(meerkat_store::FsBlobStore::new(
            tmp.path().join("blobs"),
        )));
    Box::pin(assert_build_err_not_contains(
        builder,
        "mutually exclusive",
        "conflicting",
    ))
    .await;
}

/// Injected durable stores over an ephemeral scratch directory, with no
/// storage provider: the meerkat-level bundle (runtime, detached jobs,
/// outbox) lives in the scratch directory and is genuinely fresh, and no
/// injected store is keyed by the meerkat-level realm. The build needs no
/// `meerkat_level_realm` declaration.
#[tokio::test]
async fn injected_stores_over_scratch_boot_without_a_realm_declaration() {
    let tmp = tempfile::tempdir().unwrap();
    let scratch = tmp.path().join("identity-scratch");
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alpha",
            )])))
            .schedule_store(Arc::new(meerkat_schedule::MemoryScheduleStore::new()))
            .workgraph_store(Arc::new(meerkat::MemoryWorkGraphStore::new()))
            .binary_blob_store(Arc::new(
                meerkat_meta::blob_store::ObjectStoreBlobStore::memory(),
            ))
            .scratch_dir(&scratch)
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("injected-stores-scratch-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("injected stores over scratch must boot without a realm declaration");
    assert!(runtime.identity_runtime().is_some());
    assert!(
        !scratch
            .join(meerkat_meta::storage_predecessor::PREDECESSOR_REALM_ID)
            .exists(),
        "a fresh scratch installation never uses the predecessor realm"
    );
}

#[tokio::test]
async fn identity_first_builder_bootstraps_and_exposes_identity_runtime() {
    let tmp = tempfile::tempdir().unwrap();
    let roster = Arc::new(StubRosterProvider::new(vec![durable_spec("agent:alpha")]));

    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(roster)
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("builder should bootstrap identity-first runtime");

    let identity_runtime = runtime
        .identity_runtime()
        .expect("identity runtime should be exposed");
    let status = identity_runtime
        .status(&AgentIdentity::parse("agent:alpha").unwrap())
        .await
        .expect("identity should be active");
    assert_eq!(status.profile.unwrap().as_str(), "default");
    assert_eq!(
        status.runtime_mode,
        Some(meerkat_mob::MobRuntimeMode::TurnDriven)
    );
}

#[tokio::test]
async fn identity_first_builder_reset_reprofiles_from_current_roster_provider() {
    let tmp = tempfile::tempdir().unwrap();
    let identity = AgentIdentity::parse("domain:security").unwrap();
    let roster = Arc::new(StubRosterProvider::new(vec![durable_spec_with_profile(
        identity.as_str(),
        "domain",
    )]));

    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(domain_security_definition())
            .continuity_store(Arc::new(LocalContinuityStore::in_memory().unwrap()))
            .lease_provider(Arc::new(
                meerkat_meta::identity_first::LocalLeaseProvider::new(),
            ))
            .roster_provider(roster.clone())
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-reset-reprofile-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("builder should bootstrap identity-first runtime");

    let identity_runtime = runtime
        .identity_runtime()
        .expect("identity runtime should be exposed");
    let before = identity_runtime
        .status(&identity)
        .await
        .expect("identity should start active");
    assert_eq!(before.profile.unwrap().as_str(), "domain");

    roster
        .set(vec![durable_spec_with_profile(
            identity.as_str(),
            "security",
        )])
        .await;

    let before = identity_runtime
        .status(&identity)
        .await
        .expect("identity status before reset")
        .generation
        .expect("Core holds the member before reset");
    let reset_record = identity_runtime
        .reset(&identity)
        .await
        .expect("reset should use builder-installed roster provider");

    assert!(
        reset_record.generation().get() > before.get(),
        "reset must advance Core's generation"
    );
    let after = identity_runtime
        .status(&identity)
        .await
        .expect("identity should remain active after reset");
    assert_eq!(after.profile.unwrap().as_str(), "security");

    let _ = runtime.mob_handle().stop().await;
}

#[tokio::test]
async fn identity_first_builder_reset_reprofiles_with_roster_context() {
    let tmp = tempfile::tempdir().unwrap();
    let identity = AgentIdentity::parse("domain:security").unwrap();
    let roster = Arc::new(MobDefinitionRequiredRosterProvider::new(vec![
        durable_spec_with_profile(identity.as_str(), "domain"),
    ]));

    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(domain_security_definition())
            .continuity_store(Arc::new(LocalContinuityStore::in_memory().unwrap()))
            .lease_provider(Arc::new(
                meerkat_meta::identity_first::LocalLeaseProvider::new(),
            ))
            .roster_provider(roster.clone())
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-reset-reprofile-context-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("builder should bootstrap with context-sensitive roster provider");

    let identity_runtime = runtime
        .identity_runtime()
        .expect("identity runtime should be exposed");
    assert_eq!(
        identity_runtime
            .status(&identity)
            .await
            .expect("identity should start active")
            .profile
            .unwrap()
            .as_str(),
        "domain"
    );

    roster
        .set(vec![durable_spec_with_profile(
            identity.as_str(),
            "security",
        )])
        .await;

    identity_runtime
        .reset(&identity)
        .await
        .expect("reset should pass mob_definition to context-sensitive roster provider");

    assert_eq!(
        roster.missing_definition_calls(),
        0,
        "reset must preserve the builder/context mob_definition when reading the current roster"
    );
    assert_eq!(
        identity_runtime
            .status(&identity)
            .await
            .expect("identity should remain active after reset")
            .profile
            .unwrap()
            .as_str(),
        "security"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// The mob of the warm-after-reset row: its profiles name no runtime mode, so
/// each member is autonomous (the default) and owes its kickoff turn.
fn autonomous_domain_security_definition() -> meerkat_mob::MobDefinition {
    meerkat_mob::MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "identity-builder-reset-warm-test-{}"

[profiles.domain]
model = "gpt-5.5"
external_addressable = true

[profiles.domain.tools]
comms = true
shell = false

[profiles.security]
model = "gpt-5.5"
external_addressable = true

[profiles.security.tools]
comms = true
shell = true
"#,
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
    .unwrap()
}

/// A roster spec under `profile` with the profile's runtime mode.
fn autonomous_spec(identity: &AgentIdentity, profile: &str) -> DurableAgentSpec {
    DurableAgentSpec {
        runtime_mode_override: None,
        ..durable_spec_with_profile(identity.as_str(), profile)
    }
}

/// Holds the member build Core's wake asks for under `profile`. The first
/// build of `profile` passes: a reset composes its fresh life's build before
/// Core rotates the member. Every later one waits until the test opens the
/// gate, and `held` says one is waiting.
struct WakeBuildGate {
    profile: &'static str,
    builds: AtomicUsize,
    held: tokio::sync::watch::Sender<bool>,
    open: tokio::sync::watch::Sender<bool>,
}

impl WakeBuildGate {
    fn new(profile: &'static str) -> Self {
        Self {
            profile,
            builds: AtomicUsize::new(0),
            held: tokio::sync::watch::channel(false).0,
            open: tokio::sync::watch::channel(false).0,
        }
    }

    async fn wait_held(&self) {
        let mut held = self.held.subscribe();
        tokio::time::timeout(Duration::from_mins(1), held.wait_for(|held| *held))
            .await
            .expect("Core's wake of the fresh life asks for its build")
            .expect("the gate's channel stays open");
    }

    fn open(&self) {
        self.open.send_replace(true);
    }
}

#[async_trait]
impl AgentCustomizer for WakeBuildGate {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), CustomizerError> {
        if spec.profile.as_str() != self.profile || self.builds.fetch_add(1, Ordering::SeqCst) == 0
        {
            return Ok(());
        }
        self.held.send_replace(true);
        let mut open = self.open.subscribe();
        let _ = open.wait_for(|open| *open).await;
        Ok(())
    }
}

/// What the identity runtime logs when a door's declaration meets a lifecycle
/// operation of its member in flight and waits for it to end.
const DOOR_WAITS_FOR_LIFECYCLE: &str = "waits for the lifecycle operation of its member in flight";

/// Signals when an event's message names [`DOOR_WAITS_FOR_LIFECYCLE`].
struct DoorWaitSignal(tokio::sync::watch::Sender<bool>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for DoorWaitSignal {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        if message.0.contains(DOOR_WAITS_FOR_LIFECYCLE) {
            self.0.send_replace(true);
        }
    }
}

/// A warm right after a reset that moved an autonomous identity to another
/// profile answers the woken member under the new profile, as the warm did
/// before registrations declared identities in Core's mob.
///
/// The reset seats the fresh life, and the kickoff the fresh life owes wakes
/// it: that wake is in flight when the reset answers (here its build is held
/// until the warm has asked). Core leaves a declaration of the identity to its
/// next apply while the wake runs, so the warm's door waits for the wake to
/// end, declares the identity again and wakes it, which finds it live. The
/// warm goes through the gateway's RPC dispatch, so a refusal is the code the
/// SDKs map. The door's wait is observed through its log line (this test runs
/// on one thread, so a thread-local subscriber sees every task's events), and
/// only then is the held build let through: a door that answered at once
/// answers while the build is still held.
#[tokio::test]
async fn a_warm_after_a_reprofiling_reset_waits_out_the_kickoff_wake_in_flight() {
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    let (door_waits, mut door_waited) = tokio::sync::watch::channel(false);
    // Keep a second registration alive while the door's event drives the test.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let _log_signal = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(
            DoorWaitSignal(door_waits).with_filter(
                tracing_subscriber::filter::Targets::new()
                    .with_target("meerkat_meta::identity_first", tracing::Level::DEBUG),
            ),
        ),
    );
    let tmp = tempfile::tempdir().unwrap();
    let identity = AgentIdentity::parse("kickoff:security").unwrap();
    let roster = Arc::new(StubRosterProvider::new(vec![autonomous_spec(
        &identity, "domain",
    )]));
    let gate = Arc::new(WakeBuildGate::new("security"));
    let definition = autonomous_domain_security_definition();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(definition.clone())
            .persistent_state(tmp.path().join("state"))
            .roster_provider(roster.clone())
            .agent_customizer(gate.clone())
            .identity_runtime_instance_id("builder-reset-warm-kickoff-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("builder should bootstrap the identity-first runtime");
    let identity_runtime = runtime
        .identity_runtime()
        .expect("identity runtime should be exposed");

    roster
        .set(vec![autonomous_spec(&identity, "security")])
        .await;
    let fresh = identity_runtime
        .reset(&identity)
        .await
        .expect("the reset seats the fresh life under the current roster profile");
    let fresh_session = fresh
        .session_id()
        .cloned()
        .expect("the fresh life is bound to its session");
    gate.wait_held().await;
    assert_eq!(
        identity_runtime
            .status(&identity)
            .await
            .expect("the reset identity's status")
            .profile
            .expect("the reset identity's profile")
            .as_str(),
        "security"
    );

    let ctx = meerkat_meta::rpc::IdentityFirstContext {
        runtime: identity_runtime.clone(),
        roster_provider: roster.clone(),
        topology_provider: None,
        customizer: None,
        agent_memory_provider: None,
        mob_definition: Some(definition),
        transcript_edit_service: None,
        compaction_floors: None,
    };
    let request = json!({
        "jsonrpc": "2.0",
        "id": "warm",
        "method": "meta/identity/warm",
        "params": { "identity": identity.as_str() },
    })
    .to_string();
    let warm =
        handle_unified_rpc_json(&runtime, &request, Duration::from_mins(2), None, Some(&ctx));
    tokio::pin!(warm);
    let reply = tokio::time::timeout(Duration::from_mins(2), async {
        tokio::select! {
            reply = &mut warm => reply,
            waited = door_waited.wait_for(|waited| *waited) => {
                waited.expect("the log signal's channel stays open");
                gate.open();
                (&mut warm).await
            }
        }
    })
    .await
    .expect("the warm answers, or its door waits for the wake in flight");
    let reply: serde_json::Value = serde_json::from_str(&reply).expect("a JSON-RPC reply");
    assert_eq!(
        reply["error"],
        serde_json::Value::Null,
        "the warm answers the woken fresh life once the kickoff wake in flight ends: {reply}"
    );
    assert_eq!(
        reply["result"]["session_id"],
        json!(fresh_session.to_string()),
        "the warm woke the fresh life on its own session: {reply}"
    );
    assert!(
        reply["result"]["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool == "shell")),
        "the warmed member resolves the new profile's tools: {reply}"
    );

    runtime.shutdown().await;
}

#[tokio::test]
async fn identity_first_send_does_not_park_mob_actor_until_turn_completion() {
    // The discriminator is the RATIO, not either number. A parked actor blocks
    // until the turn completes, so the test only has teeth while
    // INGRESS_BUDGET is meaningfully below TURN_DELAY. Named here, and asserted
    // below, so a later edit cannot quietly shrink the turn or grow the budget
    // until the test passes for everyone including a parked loop.
    const TURN_DELAY: Duration = Duration::from_secs(30);
    const INGRESS_BUDGET: Duration = Duration::from_secs(3);
    assert!(
        INGRESS_BUDGET.as_millis() * 5 <= TURN_DELAY.as_millis(),
        "this test discriminates only while the ingress budget is well under the \
         turn duration: a parked actor waits {TURN_DELAY:?}, so a budget of \
         {INGRESS_BUDGET:?} must stay far below it"
    );

    let tmp = tempfile::tempdir().unwrap();
    let roster = Arc::new(StubRosterProvider::new(vec![durable_spec("agent:alpha")]));

    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(roster)
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-slow-send-test")
            // The turn is deliberately far longer than the budgets below. This
            // test never waits for it to finish - it stops the mob while the
            // turn is still running - so a longer delay costs no wall clock and
            // buys margin. See the budget comment below.
            .default_llm_client(Arc::new(SlowTurnClient { delay: TURN_DELAY }))
            .build(),
    )
    .await
    .expect("builder should bootstrap identity-first runtime");

    let identity_runtime = runtime
        .identity_runtime()
        .expect("identity runtime should be exposed")
        .clone();
    // 3s against a 30s turn, not 250ms against a 2s turn.
    //
    // The property under test is "this acks at INGRESS rather than at turn
    // completion", and the discriminator is that it returns while the turn is
    // still running - not that it returns within any particular wall clock. A
    // parked actor would block for the full 30s, so 3s still fails it decisively
    // while tolerating an order of magnitude more scheduling noise.
    //
    // At 250ms against a 2s turn this hard-failed twice on loaded CI runners
    // (2026-08-30/31, PRs #367 and #372) with `Elapsed` - the missed-deadline
    // signature of a load flake, not of a parked loop. The binary has no retry
    // group, so each occurrence was a red build.
    tokio::time::timeout(
        INGRESS_BUDGET,
        identity_runtime.send(
            &AgentIdentity::parse("agent:alpha").unwrap(),
            &meerkat_core::ContentInput::Text("start slow turn".to_string()),
        ),
    )
    .await
    .expect("identity send should ack at ingress, not turn completion")
    .expect("identity send should be accepted");

    Box::pin(tokio::time::timeout(
        INGRESS_BUDGET,
        runtime
            .mob_handle()
            .spawn_spec(meerkat_mob::SpawnMemberSpec::from_wire(
                "default".to_string(),
                // meerkat 0.7: MemberCommsName is fail-closed; raw mob member
                // ids must be identifier-safe (no ":").
                "agent-beta".to_string(),
                Some("You are beta.".into()),
                None,
                None,
            )),
    ))
    .await
    .expect("mob actor should still process spawn while alpha turn runs")
    .expect("spawn should succeed");

    let _ = runtime.mob_handle().stop().await;
}

/// A lazy build seats every roster identity in the mob, bound to its
/// session with nothing built, so each one is a member peers reach and reads
/// `active`, and none is materialized or hydrated.
///
/// Release only: seating 1,000 members runs MobMachine's generated invariant
/// checks on every seat in a debug build, and two of them are quadratic in
/// the member count, so the debug row takes minutes, not a hang. A release
/// test run still runs it.
#[tokio::test]
#[cfg_attr(
    debug_assertions,
    ignore = "scale row: run in the release profile (debug invariant checks are quadratic per seat)"
)]
async fn identity_first_builder_lazy_materialize_seats_a_large_roster_without_materializing() {
    let tmp = tempfile::tempdir().unwrap();
    let specs = (0..1_000)
        .map(|index| durable_spec(&format!("agent:{index}")))
        .collect::<Vec<_>>();
    let records = specs
        .iter()
        .map(|spec| {
            (
                spec.identity.clone(),
                continuity_record(spec.identity.as_str()),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let continuity_store = Arc::new(CountingReadyContinuityStore::new(records));

    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(continuity_store.clone())
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(StubRosterProvider::new(specs)))
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-lazy-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("lazy builder should seat the roster");

    assert_eq!(
        continuity_store.load_snapshot_calls(),
        0,
        "lazy build must not hydrate session snapshots"
    );
    assert_eq!(
        continuity_store.upsert_calls(),
        0,
        "lazy build must not rewrite continuity records"
    );
    let handle = runtime.mob_handle();
    assert_eq!(
        handle.list_members_including_retiring().await.len(),
        1_000,
        "every roster identity is a member of the mob"
    );
    assert_eq!(
        handle.member_materialization_for_test(&meerkat_meta::member_comms_id::mob_member_id(
            "agent:42"
        )),
        Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Dormant),
        "a seat materializes nothing"
    );
    let identity_runtime = runtime
        .identity_runtime()
        .expect("identity runtime should be exposed");
    let status = identity_runtime
        .status(&AgentIdentity::parse("agent:42").unwrap())
        .await
        .expect("a seated identity should be inspectable");
    assert_eq!(status.state, IdentityLifecycleState::Active);
    assert!(
        status.session_id.is_some(),
        "a seated identity is bound to its session before any delivery"
    );
    assert_eq!(status.profile.unwrap().as_str(), "default");
    let bootstrap = identity_runtime.identity_bootstrap_status();
    assert_eq!(bootstrap.mode, IdentityBootstrapMode::LazyMaterialize);
    assert!(bootstrap.complete);
    assert!(bootstrap.ready);
    assert_eq!(bootstrap.counts.active, 1_000);
    assert_eq!(bootstrap.counts.dormant, 0);
    assert_eq!(
        bootstrap.identities[&AgentIdentity::parse("agent:42").unwrap()].state,
        IdentityBootstrapState::Active
    );
}

/// Class 2 regression guard. The public refresh API (`refresh_desired_topology`
/// - the console add-member and reconcile path) used to force a full
/// continuity-payload read per Ready member even when the live bridge resumes
/// by session id and never looks at the payload: 14MB/60s to 94MB/180s per
/// one-word turn in production. A bridge seats the identity on its durable
/// Core session by id and is never handed the payload, so startup and
/// refresh cost ZERO snapshot reads with a bridge installed.
///
/// The outcome must still classify as `Resumed` - the verdict comes from the
/// bridge's seat on the identity's own session, not from snapshot presence -
/// and the bridge must be handed the recorded session id.
#[tokio::test]
async fn identity_first_public_eager_refresh_elides_snapshot_load() {
    let specs = vec![durable_spec("agent:alpha")];
    let identity = specs[0].identity.clone();
    let record = continuity_record("agent:alpha");
    let recorded_session = record.session_id.clone();
    let records = BTreeMap::from([(identity.clone(), record)]);
    // Deliberately non-empty: the store HAS a payload, restore just never
    // reads it while a bridge is installed.
    let unread_store_payload = SessionSnapshot {
        data: b"public-refresh-payload".to_vec(),
    };
    let continuity_store =
        Arc::new(CountingReadyContinuityStore::new(records).with_snapshot(unread_store_payload));
    let bridge = Arc::new(RecordingResumeBridge::new());
    // Core's member history holds the identity's last session: its member
    // was bound to the recorded session and has since retired, so the
    // identity is seated on that session again.
    let retired_member = bridge.core.bind_live(
        &identity,
        &specs[0].profile,
        0,
        Some(recorded_session.clone()),
    );
    bridge.core.retire(&retired_member);
    let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: continuity_store.clone(),
        lease_provider: Arc::new(StubLeaseProvider),
        runtime_instance_id: "public-eager-refresh-snapshot-test".to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: Some(bridge.clone()),
        default_timeout: None,
    }));
    let context = IdentityFirstRuntimeContext::new(
        identity_runtime,
        Arc::new(StubRosterProvider::new(specs)),
        None,
        None,
        None,
    );

    let result = context
        .refresh_desired_topology()
        .await
        .expect("public eager refresh should succeed");
    assert_eq!(
        continuity_store.load_snapshot_calls(),
        0,
        "public refresh must not read the continuity payload while a bridge is installed"
    );
    assert!(
        matches!(&result.outcomes[&identity], RestoreOutcome::Resumed { .. }),
        "a seat on the identity's own session must report Resumed"
    );
    assert_eq!(
        bridge.resumed_session(),
        Some(recorded_session),
        "the bridge must be handed the recorded Core session id"
    );
}

/// A lazy build seats every identity, so the console lists and inspects
/// each one `ready` on the session Core bound it to, and neither read
/// materializes a member or loads a snapshot.
#[tokio::test]
async fn identity_first_builder_lazy_console_lists_and_inspects_seated_identities() {
    let tmp = tempfile::tempdir().unwrap();
    let specs = vec![durable_spec("agent:alpha"), durable_spec("agent:beta")];
    let alpha_record = continuity_record("agent:alpha");
    let beta_record = continuity_record("agent:beta");
    let alpha_record_session = alpha_record.session_id.to_string();
    let records = BTreeMap::from([
        (AgentIdentity::parse("agent:alpha").unwrap(), alpha_record),
        (AgentIdentity::parse("agent:beta").unwrap(), beta_record),
    ]);
    let continuity_store = Arc::new(CountingReadyContinuityStore::new(records));

    let runtime = Arc::new(
        Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(test_definition())
                .continuity_store(continuity_store.clone())
                .lease_provider(Arc::new(StubLeaseProvider))
                .roster_provider(Arc::new(StubRosterProvider::new(specs)))
                .scratch_dir(tmp.path())
                .ephemeral_runtime_store(true)
                .identity_runtime_instance_id("builder-lazy-console-test")
                .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("lazy builder should seat the roster"),
    );
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime(ConsoleRuntimeRegistration {
        runtime_key: "runtime-a".to_string(),
        runtime: runtime.clone(),
        identity_namespace: "prod".to_string(),
        visibility_policy: Arc::new(AllowAllConsoleVisibilityPolicy),
    });
    let alpha_member = meerkat_meta::member_comms_id::mob_member_id("agent:alpha");
    let dormant = Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Dormant);

    let records = aggregator
        .list_identities()
        .await
        .expect("console identity list should work");
    let alpha = records
        .iter()
        .find(|record| record.identity == "prod/agent:alpha")
        .expect("seated alpha should be visible");
    assert_eq!(alpha.health, "ready");
    assert_eq!(alpha.visibility, ConsoleVisibility::Addressable);
    // A seated identity's session is Core's binding: Core never held alpha,
    // so it bound a fresh session, and Meta's continuity record supplies
    // none.
    let alpha_session = alpha
        .session_id
        .clone()
        .expect("a seated identity is bound to a session");
    assert_ne!(alpha_session, alpha_record_session);
    let handle = runtime.mob_handle();
    assert_eq!(
        handle.list_members_including_retiring().await.len(),
        2,
        "every roster identity is a member of the mob"
    );
    assert_eq!(
        handle.member_materialization_for_test(&alpha_member),
        dormant,
        "console listing must not materialize a seated identity"
    );
    assert_eq!(
        continuity_store.load_snapshot_calls(),
        0,
        "console listing must not load session snapshots"
    );

    let inspection = Box::pin(aggregator.inspect_identity("prod/agent:alpha"))
        .await
        .expect("console inspect should not fail")
        .expect("seated alpha should be inspectable");
    assert_eq!(inspection.identity.health, "ready");
    assert_eq!(inspection.identity.session_id, Some(alpha_session));
    assert!(inspection.peers.is_empty());
    assert_eq!(
        handle.member_materialization_for_test(&alpha_member),
        dormant,
        "console inspection must not materialize a seated identity"
    );
}

/// The console identity list answers Core's member id on a live identity's
/// row, the value `meta/status_identity` answers: the live roster row the
/// list prefers keeps the durable row's member id of the same binding.
#[tokio::test]
async fn the_console_identity_list_answers_a_live_identity_member_id() {
    let tmp = tempfile::tempdir().unwrap();
    let mob_id = unique_builder_mob_id();
    let runtime = Arc::new(
        Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(test_definition_with_id(&mob_id))
                .persistent_state(tmp.path().join("root"))
                .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                    "agent:alice",
                )])))
                .identity_runtime_instance_id("console-member-id-test")
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("build"),
    );
    let identity = AgentIdentity::parse("agent:alice").unwrap();
    let identity_runtime = runtime.identity_runtime().expect("identity runtime");
    identity_runtime
        .send(
            &identity,
            &meerkat_core::ContentInput::Text("make me live".to_string()),
        )
        .await
        .expect("turn");
    let status = identity_runtime.status(&identity).await.expect("status");
    assert!(
        status.agent_runtime_id.is_some(),
        "alice is live: {status:?}"
    );
    let member_id = status
        .member_id
        .clone()
        .expect("a bound identity has a member id");

    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime(ConsoleRuntimeRegistration {
        runtime_key: "runtime-a".to_string(),
        runtime: runtime.clone(),
        identity_namespace: "prod".to_string(),
        visibility_policy: Arc::new(AllowAllConsoleVisibilityPolicy),
    });
    let records = aggregator
        .list_identities()
        .await
        .expect("console identity list");
    let alice = records
        .iter()
        .filter(|record| record.identity == "prod/agent:alice")
        .collect::<Vec<_>>();
    assert_eq!(alice.len(), 1, "one row for alice: {records:#?}");
    assert_eq!(
        alice[0].member_id.as_deref(),
        Some(member_id.as_str()),
        "{records:#?}"
    );
    drop(identity_runtime);
    tokio::time::timeout(Duration::from_mins(1), runtime.shutdown())
        .await
        .expect("shutdown");
}

#[tokio::test]
async fn identity_first_builder_rejects_zero_background_warm_concurrency() {
    let tmp = tempfile::tempdir().unwrap();
    let builder = UnifiedRuntimeBuilder::default()
        .definition(test_definition())
        .continuity_store(Arc::new(StubContinuityStore))
        .lease_provider(Arc::new(StubLeaseProvider))
        .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
            "agent:alpha",
        )])))
        .scratch_dir(tmp.path())
        .ephemeral_runtime_store(true)
        .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
            concurrency: Some(0),
        })
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()));

    Box::pin(assert_build_err_contains(builder, "concurrency")).await;
}

#[tokio::test]
async fn identity_first_builder_rejects_excessive_background_warm_concurrency() {
    let tmp = tempfile::tempdir().unwrap();
    let builder = UnifiedRuntimeBuilder::default()
        .definition(test_definition())
        .continuity_store(Arc::new(StubContinuityStore))
        .lease_provider(Arc::new(StubLeaseProvider))
        .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
            "agent:alpha",
        )])))
        .scratch_dir(tmp.path())
        .ephemeral_runtime_store(true)
        .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
            concurrency: Some(17),
        })
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()));

    Box::pin(assert_build_err_contains(builder, "at most 16")).await;
}

#[tokio::test]
async fn identity_first_builder_every_explicit_mode_requires_roster_provider() {
    for mode in [
        IdentityBootstrapMode::EagerMaterialize,
        IdentityBootstrapMode::LazyMaterialize,
        IdentityBootstrapMode::LazyWithBackgroundWarm {
            concurrency: Some(2),
        },
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let builder = UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .persistent_state(tmp.path())
            .identity_bootstrap_mode(mode)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()));

        Box::pin(assert_build_err_contains(builder, "roster_provider")).await;
    }
}

// The eager row that broke a wake through a broken continuity store is gone:
// since 0.9.4 the identity runtime reads no continuity store, so no store can
// break a wake. A typed terminal refusal settling the bootstrap status as
// broken, without a timeout, is pinned by identity_first_role_migration_on_resume.

#[tokio::test]
async fn identity_first_failed_builder_terminates_runtime_owned_memory_supervisors() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let mob_id = unique_builder_mob_id();
    let identity = AgentIdentity::parse("agent:alpha").unwrap();
    // Re-anchored at the meerkat 0.8.22 / mobkit 0.8.16 pair (1ff4c8ca
    // park-as-Broken): a per-member customizer failure now parks Broken and
    // cannot fail the build, so the supervisor-teardown contract is exercised
    // by a FLEET-level roster-uniqueness failure that still aborts bootstrap
    // with the memory stack's runtime-owned supervisors already constructed.
    let engines = || meerkat_meta::memory_wiring::MemoryEnginesConfig {
        steward: meerkat_meta::memory::steward::StewardConfig {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };

    let failed = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(state.clone())
            .persistent_agent_memory_stack(AgentMemoryConfig::default(), engines())
            .roster_provider(Arc::new(StubRosterProvider::new(vec![
                durable_spec(identity.as_str()),
                durable_spec(identity.as_str()),
            ])))
            .identity_runtime_instance_id("builder-failed-memory-supervisor-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await;
    let error = match failed {
        Ok(_) => panic!("a duplicate-identity roster must abort bootstrap fleet-level"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains(identity.as_str()),
        "the fleet-level rejection must name the duplicated identity: {error}"
    );

    // The failed runtime must have aborted/joined its memory observer and
    // steward before returning Err, leaving the same durable stack reusable
    // immediately by a fresh runtime.
    let retry = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(state)
            .persistent_agent_memory_stack(AgentMemoryConfig::default(), engines())
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                identity.as_str(),
            )])))
            .identity_runtime_instance_id("builder-memory-supervisor-retry-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("memory stack should be immediately reusable after failed bootstrap cleanup");
    retry.shutdown().await;
}

/// The background warm is off the ready path: the pass reports ready with
/// every identity active, and the warm then wakes each identity through
/// Core without changing the bootstrap status.
#[tokio::test]
async fn identity_first_builder_background_warm_is_ready_at_the_pass_and_wakes_every_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let specs = vec![durable_spec("agent:alpha"), durable_spec("agent:beta")];
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(StubRosterProvider::new(specs)))
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-background-warm-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
                concurrency: Some(2),
            })
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("background-warm builder should return after metadata registration");

    let identity_runtime = runtime.identity_runtime().expect("identity runtime");
    // Ready at the pass, before the warm is waited for.
    let at_ready = identity_runtime.identity_bootstrap_status();
    assert!(at_ready.complete && at_ready.ready, "{at_ready:?}");
    let (status, timed_out) = identity_runtime
        .wait_identity_bootstrap_terminal(Duration::from_secs(5))
        .await;
    assert!(!timed_out, "the pass is terminal at once");
    assert!(status.complete);
    assert!(
        status.ready,
        "every seated identity is active from ready: {status:?}"
    );
    assert_eq!(status.counts.active, 2);
    assert_eq!(status.counts.broken, 0);
    assert!(
        status
            .identities
            .values()
            .all(|entry| entry.state == IdentityBootstrapState::Active)
    );

    wait_until_warmed(&runtime, &["agent:alpha", "agent:beta"]).await;
    assert_eq!(
        identity_runtime.identity_bootstrap_status(),
        status,
        "the warm changes no bootstrap state"
    );

    runtime.shutdown().await;
}

#[tokio::test]
async fn identity_first_builder_failed_pre_spawn_hook_never_starts_background_warm() {
    let tmp = tempfile::tempdir().unwrap();
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits,
        failing_identity: None,
        seated: None,
    });
    let hook: meerkat_meta::unified_runtime::PreSpawnHook = Box::new(|| {
        Box::pin(async {
            // Give an incorrectly early background warmer a deterministic
            // scheduling window before the builder fails.
            tokio::time::sleep(Duration::from_millis(50)).await;
            Err(
                Box::new(std::io::Error::other("injected pre-spawn failure"))
                    as Box<dyn std::error::Error + Send>,
            )
        })
    });

    let builder = UnifiedRuntimeBuilder::default()
        .definition(test_definition())
        .continuity_store(Arc::new(StubContinuityStore))
        .lease_provider(Arc::new(StubLeaseProvider))
        .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
            "agent:alpha",
        )])))
        .agent_customizer(customizer.clone())
        .scratch_dir(tmp.path())
        .ephemeral_runtime_store(true)
        .identity_runtime_instance_id("builder-failed-hook-background-warm-test")
        .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
            concurrency: Some(1),
        })
        .pre_spawn_hook(hook)
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()));

    Box::pin(assert_build_err_contains(
        builder,
        "injected pre-spawn failure",
    ))
    .await;
    tokio::task::yield_now().await;
    assert_eq!(
        customizer.entered.load(Ordering::SeqCst),
        0,
        "a failed build must not leave background identity work behind"
    );
}

#[tokio::test]
async fn identity_first_failed_pre_spawn_releases_persistent_runtime_authority() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let mob_id = unique_builder_mob_id();
    let hook: meerkat_meta::unified_runtime::PreSpawnHook = Box::new(|| {
        Box::pin(async {
            Err(Box::new(std::io::Error::other(
                "injected persistent pre-spawn failure",
            )) as Box<dyn std::error::Error + Send>)
        })
    });
    let roster = Arc::new(StubRosterProvider::new(vec![durable_spec("agent:alpha")]));

    let failed = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(state.clone())
            .roster_provider(roster.clone())
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
            .pre_spawn_hook(hook)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await;
    let error = match failed {
        Ok(_) => panic!("pre-spawn hook failure must fail the build"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("injected persistent pre-spawn failure")
    );

    let retry = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(state)
            .roster_provider(roster)
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("failed pre-spawn build must release persistent controller authority");
    retry.shutdown().await;
}

#[tokio::test]
async fn classic_discovery_failure_terminates_runtime_owned_memory_supervisors() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let mob_id = unique_builder_mob_id();
    let engines = || meerkat_meta::memory_wiring::MemoryEnginesConfig {
        steward: meerkat_meta::memory::steward::StewardConfig {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let discovery = StaticDiscovery {
        specs: vec![AgentDiscoverySpec {
            profile: "missing-profile".to_string(),
            meerkat_id: "invalid-discovery-member".to_string(),
            labels: None,
            context: None,
            additional_instructions: Vec::new(),
            resume_session_id: None,
        }],
    };

    let failed = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(state.clone())
            .persistent_agent_memory_stack(AgentMemoryConfig::default(), engines())
            .discovery(discovery)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await;
    assert!(
        failed.is_err(),
        "invalid discovered profile must fail build"
    );

    let retry = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(state)
            .persistent_agent_memory_stack(AgentMemoryConfig::default(), engines())
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("classic discovery failure must join memory supervisors before returning");
    retry.shutdown().await;
}

/// A session bridge whose Core reads answer from what its seats, creates and
/// resumes committed (see `support/core_members.rs`).
#[derive(Default)]
struct CoreBackedBridge {
    core: CoreMembers,
}

#[async_trait]
impl SessionBridge for CoreBackedBridge {
    async fn create_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
    ) -> Result<meerkat_meta::identity_first::MemberRuntimeBinding, BridgeError> {
        let agent_runtime_id =
            meerkat_meta::identity_first::AgentRuntimeId::parse(&format!("rt:{identity}:0"))
                .map_err(|error| BridgeError::Mob(error.to_string()))?;
        let binding = meerkat_meta::identity_first::MemberRuntimeBinding {
            agent_runtime_id,
            session_id: Some(meerkat_core::types::SessionId::new()),
        };
        self.core.bind(identity, &binding, &spec.profile);
        Ok(binding)
    }

    async fn resume_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
        session_id: &meerkat_core::types::SessionId,
        _resume_from_role: Option<&meerkat_mob::ProfileName>,
    ) -> Result<ResumeSessionOutcome, BridgeError> {
        let agent_runtime_id =
            meerkat_meta::identity_first::AgentRuntimeId::parse(&format!("rt:{identity}:0"))
                .map_err(|error| BridgeError::Mob(error.to_string()))?;
        self.core.bind(
            identity,
            &meerkat_meta::identity_first::MemberRuntimeBinding {
                agent_runtime_id: agent_runtime_id.clone(),
                session_id: Some(session_id.clone()),
            },
            &spec.profile,
        );
        Ok(ResumeSessionOutcome::Resumed {
            session_id: session_id.clone(),
            agent_runtime_id,
        })
    }

    /// Core seats each identity on the session the request names, or on a
    /// fresh one, at the generation after its last binding.
    async fn seat_dormant_members(
        &self,
        requests: Vec<meerkat_meta::identity_first::bridge::DormantSeatRequest>,
    ) -> Result<
        Vec<(
            AgentIdentity,
            meerkat_meta::identity_first::bridge::DormantSeatResult,
        )>,
        BridgeError,
    > {
        let mut seated = Vec::with_capacity(requests.len());
        for request in requests {
            let session_id = request
                .session
                .unwrap_or_else(meerkat_core::types::SessionId::new);
            let generation = self
                .core
                .last_member_binding(&request.identity)?
                .map_or(0, |binding| binding.generation().get() + 1);
            self.core.bind_live(
                &request.identity,
                &request.spec.profile,
                generation,
                Some(session_id.clone()),
            );
            seated.push((
                request.identity,
                meerkat_meta::identity_first::bridge::DormantSeatResult::Seated { session_id },
            ));
        }
        Ok(seated)
    }

    async fn live_member(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_meta::identity_first::MemberRuntimeBinding>, BridgeError> {
        self.core.live_member(identity)
    }

    async fn live_member_scope(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_mob::MemberDeliveryScope>, BridgeError> {
        self.core.live_member_scope(identity)
    }

    async fn ensure_member_live(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_meta::identity_first::MemberRuntimeBinding>, BridgeError> {
        self.core.live_member(identity)
    }

    async fn member_binding_history(
        &self,
    ) -> Result<meerkat_mob::MemberBindingHistory, BridgeError> {
        self.core.history()
    }

    async fn identity_entry(
        &self,
        identity: &meerkat_meta::identity_first::AgentIdentity,
    ) -> Result<
        meerkat_meta::identity_first::CoreIdentityEntry,
        meerkat_meta::identity_first::BridgeError,
    > {
        Ok(self.core.identity_entry(identity))
    }

    async fn last_member_binding(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_mob::MemberBinding>, BridgeError> {
        self.core.last_member_binding(identity)
    }

    async fn identity_management(
        &self,
        _identity: &AgentIdentity,
    ) -> Result<meerkat_mob::MemberIdentityManagement, BridgeError> {
        Ok(meerkat_mob::MemberIdentityManagement::CommandDriven)
    }

    /// Every member this double holds is on the roster the test restores,
    /// so no durable member is ever unlisted.
    async fn durable_identity_members(
        &self,
    ) -> Result<Vec<meerkat_mob::MemberBinding>, BridgeError> {
        Ok(Vec::new())
    }

    async fn deliver_admitted(
        &self,
        _runtime_id: &meerkat_meta::identity_first::AgentRuntimeId,
        _delivery: BridgeDelivery,
    ) -> Result<meerkat_core::types::SessionId, BridgeError> {
        Err(BridgeError::Unsupported {
            operation: "deliver_admitted",
        })
    }

    async fn checkpoint_session(
        &self,
        _runtime_id: &meerkat_meta::identity_first::AgentRuntimeId,
        _session_id: &meerkat_core::types::SessionId,
    ) -> Result<SessionSnapshot, BridgeError> {
        Err(BridgeError::Unsupported {
            operation: "checkpoint_session",
        })
    }

    async fn retire_member(
        &self,
        runtime_id: &meerkat_meta::identity_first::AgentRuntimeId,
    ) -> Result<(), BridgeError> {
        self.core.retire(runtime_id);
        Ok(())
    }

    async fn apply_declared_roster(
        &self,
        roster: meerkat_meta::identity_first::DeclaredRosterRequest,
    ) -> Result<
        meerkat_meta::identity_first::DeclaredRosterAnswer,
        meerkat_meta::identity_first::BridgeError,
    > {
        apply_through_own_seats(self, &roster).await
    }
}

#[tokio::test]
async fn durable_restore_customizers_for_different_aliases_run_concurrently() {
    let specs = vec![durable_spec("agent:alpha"), durable_spec("agent:beta")];
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits: permits.clone(),
        failing_identity: None,
        seated: None,
    });
    // A runtime without a session bridge only registers and seats nothing,
    // so it runs no customizer: the identities are seated through a Core
    // double, each seat building its draft with the customizer first.
    let runtime = IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: Arc::new(StubContinuityStore),
        lease_provider: Arc::new(StubLeaseProvider),
        runtime_instance_id: "durable-restore-alias-concurrency-test".to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: Some(Arc::new(CoreBackedBridge::default())),
        default_timeout: None,
    });

    let restore = restore_flow(&runtime, &specs, None, Some(customizer.as_ref()));
    let observe_concurrency = async {
        let observed = tokio::time::timeout(Duration::from_secs(2), async {
            while customizer.entered.load(Ordering::SeqCst) < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_ok();
        permits.add_permits(2);
        observed
    };
    let (result, observed_concurrency) = tokio::join!(restore, observe_concurrency);

    assert!(
        observed_concurrency,
        "different durable aliases must not collapse restore customizers onto one namespace lock"
    );
    let result = result.expect("durable restore should complete");
    assert_eq!(result.outcomes.len(), 2);
    assert!(
        result
            .outcomes
            .values()
            .all(|outcome| matches!(outcome, RestoreOutcome::Created { .. })),
        "each identity is seated on a fresh session once its draft is built: {:?}",
        result.outcomes.keys().collect::<Vec<_>>()
    );
}

/// Wait (bounded) until Core holds each of `identities` materialized
/// (`Live`): the background warm woke them.
async fn wait_until_warmed(runtime: &meerkat_meta::UnifiedRuntime, identities: &[&str]) {
    let handle = runtime.mob_handle();
    let live = Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Live);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !identities.iter().all(|identity| {
            handle.member_materialization_for_test(&meerkat_meta::member_comms_id::mob_member_id(
                identity,
            )) == live
        }) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the background warm wakes every identity");
}

/// Twenty roster identities under `lazy_with_background_warm` with the
/// mode's `mode_concurrency`: the warm runs off the ready path and holds
/// exactly `in_flight` builds at once, never one more. The pass is ready,
/// with all 20 identities seated and active, before any warm build is
/// released, and the warm changes no bootstrap state. A warm build the host
/// refuses leaves that identity's customizer tools pending with the host's
/// reason, and the bootstrap stays ready. The host is asked once more for
/// that identity: Core refuses the warm's wake for the build preparation
/// the host asked to retry, and the door retries the preparation once, as
/// it does on every lane.
async fn warm_twenty_identities(mode_concurrency: Option<usize>, in_flight: usize, instance: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let names = (0..20)
        .map(|index| format!("agent:warm-{index:02}"))
        .collect::<Vec<_>>();
    let failing = AgentIdentity::parse("agent:warm-07").unwrap();
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits: permits.clone(),
        failing_identity: Some(failing.clone()),
        seated: Some(Mutex::default()),
    });
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(StubRosterProvider::new(
                names.iter().map(|name| durable_spec(name)).collect(),
            )))
            .agent_customizer(customizer.clone())
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id(instance)
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
                concurrency: mode_concurrency,
            })
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("background-warm builder should return before the warm's builds finish");
    let identity_runtime = runtime.identity_runtime().expect("identity runtime");

    // Ready at the end of the pass: every identity is seated and active, and
    // no warm build has been released yet.
    let at_ready = identity_runtime.identity_bootstrap_status();
    assert!(at_ready.complete && at_ready.ready, "{at_ready:?}");
    assert_eq!(at_ready.counts.active, 20, "{at_ready:?}");
    assert_eq!(at_ready.counts.warming, 0, "{at_ready:?}");
    assert_eq!(at_ready.counts.dormant, 0, "{at_ready:?}");

    tokio::time::timeout(Duration::from_secs(10), async {
        while customizer.entered.load(Ordering::SeqCst) < in_flight {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the warm holds its bound's builds in flight at once");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        customizer.entered.load(Ordering::SeqCst),
        in_flight,
        "the warm never holds more than its bound's builds in flight"
    );
    let warming = identity_runtime.identity_bootstrap_status();
    assert!(warming.complete && warming.ready, "{warming:?}");
    assert_eq!(warming.counts.active, 20, "{warming:?}");
    assert_eq!(warming.counts.warming, 0, "{warming:?}");

    // One permit more than identities: the refused identity's build is
    // asked for twice, by design (the door's one retry of the build
    // preparation Core refused the warm's wake for), so the host is asked
    // 21 times for 20 identities.
    permits.add_permits(names.len() + 1);
    tokio::time::timeout(Duration::from_secs(10), async {
        while customizer.entered.load(Ordering::SeqCst) < names.len() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("every identity's warm build runs");
    let warmed = names
        .iter()
        .map(String::as_str)
        .filter(|name| *name != failing.as_str())
        .collect::<Vec<_>>();
    wait_until_warmed(&runtime, &warmed).await;

    // The refused build leaves the identity's tools pending with the host's
    // reason; the bootstrap is untouched.
    let pending = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = identity_runtime.status(&failing).await.unwrap();
            if let Some(pending) = status.customizer_tools_pending {
                break pending;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the refused warm build is recorded");
    assert!(
        pending.reason.contains("injected warm failure"),
        "{pending:?}"
    );
    // The host was asked once per identity and once more for the refused
    // one, never again.
    tokio::time::timeout(Duration::from_secs(10), async {
        while customizer.entered.load(Ordering::SeqCst) < names.len() + 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the door retries the refused identity's build preparation once");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        customizer.entered.load(Ordering::SeqCst),
        names.len() + 1,
        "the host is asked once more for the refused identity, never again"
    );
    let after = identity_runtime.identity_bootstrap_status();
    assert!(after.complete && after.ready, "{after:?}");
    assert_eq!(after.counts.active, 20, "{after:?}");
    assert_eq!(after.counts.broken, 0, "{after:?}");

    runtime.shutdown().await;
}

/// The lead row: without a mode `concurrency` the warm wakes at most the
/// member restore's bound at once (`META_IDENTITY_RESTORE_CONCURRENCY`, 16
/// by default; this row assumes it is unset), off the ready path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_warm_wakes_twenty_identities_at_most_the_restore_bound_at_once_off_the_ready_path()
 {
    warm_twenty_identities(None, 16, "builder-background-warm-bounded-test").await;
}

/// A host that sets the mode's `concurrency` keeps it: with 1 the warm wakes
/// one identity at a time, off the ready path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_warm_with_concurrency_one_wakes_one_identity_at_a_time_off_the_ready_path() {
    warm_twenty_identities(Some(1), 1, "builder-background-warm-one-test").await;
}

#[tokio::test]
async fn identity_first_shutdown_cancels_blocked_background_warm() {
    let tmp = tempfile::tempdir().unwrap();
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits,
        failing_identity: None,
        seated: Some(Mutex::default()),
    });
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alpha",
            )])))
            .agent_customizer(customizer.clone())
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-background-warm-shutdown-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
                concurrency: Some(1),
            })
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("background-warm builder should return while customization is blocked");

    tokio::time::timeout(Duration::from_secs(2), async {
        while customizer.entered.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("warm task should enter the build Core's materialization asks for");

    tokio::time::timeout(Duration::from_secs(2), runtime.shutdown())
        .await
        .expect("shutdown must cancel and join the warm's blocked build");
}

#[tokio::test]
async fn identity_first_shutdown_joins_abandoned_foreground_materialization_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    let identity = AgentIdentity::parse("agent:alpha").unwrap();
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits: permits.clone(),
        failing_identity: Some(identity.clone()),
        seated: Some(Mutex::default()),
    });
    let runtime = Arc::new(
        Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(test_definition())
                .continuity_store(Arc::new(StubContinuityStore))
                .lease_provider(Arc::new(StubLeaseProvider))
                .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                    "agent:alpha",
                )])))
                .agent_customizer(customizer.clone())
                .scratch_dir(tmp.path())
                .ephemeral_runtime_store(true)
                .identity_runtime_instance_id("builder-foreground-materialize-shutdown-test")
                .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("lazy builder should seat the identity"),
    );

    let outer = tokio::spawn({
        let identity_runtime = runtime.identity_runtime().unwrap().clone();
        let identity = identity.clone();
        async move { identity_runtime.materialize_tracked(&identity).await }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while customizer.entered.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("foreground materialization should enter customization");

    // Simulate an RPC handler being dropped once customization started. The
    // runtime-owned operation must outlive this result waiter.
    outer.abort();
    assert!(outer.await.unwrap_err().is_cancelled());

    tokio::time::timeout(Duration::from_secs(2), runtime.shutdown())
        .await
        .expect("shutdown must cancel and join the abandoned pre-session transaction");
}

/// A refresh whose caller went away is a runtime-owned reconcile
/// transaction, and the build of a seat's draft is its cancellation
/// boundary: shutdown cancels the transaction there, before Core is asked to
/// seat anything, and returns without waiting for the blocked build.
#[tokio::test]
async fn identity_first_shutdown_cancels_an_abandoned_reconcile_at_its_seat_build() {
    let tmp = tempfile::tempdir().unwrap();
    let alpha_spec = durable_spec("agent:alpha");
    let roster = Arc::new(StubRosterProvider::new(vec![alpha_spec.clone()]));
    let permits = Arc::new(tokio::sync::Semaphore::new(1));
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits,
        failing_identity: None,
        seated: None,
    });
    let runtime = Arc::new(
        Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(test_definition())
                .continuity_store(Arc::new(StubContinuityStore))
                .lease_provider(Arc::new(StubLeaseProvider))
                .roster_provider(roster.clone())
                .agent_customizer(customizer.clone())
                .scratch_dir(tmp.path())
                .ephemeral_runtime_store(true)
                .identity_runtime_instance_id("builder-abandoned-reconcile-shutdown-test")
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("the initial seat of alpha should consume the first customizer permit"),
    );

    // A seated identity is reconciled in place without rebuilding or
    // re-running its customizer. Add a new desired identity so this refresh
    // still builds a seat's draft under an abandoned runtime-owned reconcile
    // transaction.
    roster
        .set(vec![alpha_spec, durable_spec("agent:beta")])
        .await;

    let outer = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.refresh_desired_topology().await }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while customizer.entered.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("reconcile should build the new identity's seat under its runtime-owned task");
    outer.abort();
    assert!(outer.await.unwrap_err().is_cancelled());

    // The seat's build is the transaction's cancellation boundary: shutdown
    // cancels it there, before Core is asked to seat anything, and joins the
    // transaction without waiting for the build's permit.
    tokio::time::timeout(Duration::from_secs(5), runtime.shutdown())
        .await
        .expect("shutdown should cancel the blocked seat build and join the reconcile");
    assert_eq!(
        customizer.entered.load(Ordering::SeqCst),
        2,
        "no build runs once shutdown cancelled the reconcile's seat"
    );
    let status = runtime
        .identity_runtime()
        .unwrap()
        .status(&AgentIdentity::parse("agent:alpha").unwrap())
        .await
        .unwrap();
    // The status reads Core's facts, never this runtime's shutdown: Core's
    // stopped mob still holds the identity's member.
    assert_eq!(
        status.state,
        IdentityLifecycleState::Active,
        "post-shutdown status reads the member Core holds"
    );
    let beta = meerkat_meta::member_comms_id::roster_member_id_for_identity("agent:beta");
    assert!(
        runtime
            .mob_handle()
            .list_all_members()
            .await
            .iter()
            .all(|entry| entry.agent_identity != beta),
        "Core seated nothing for the cancelled reconcile"
    );
}

#[tokio::test]
async fn identity_first_reconcile_publishes_nonterminal_status_before_provider_wait() {
    let tmp = tempfile::tempdir().unwrap();
    let permits = Arc::new(tokio::sync::Semaphore::new(1));
    let topology = Arc::new(GatedTopologyProvider {
        entered: AtomicUsize::new(0),
        permits: permits.clone(),
    });
    let runtime = Arc::new(
        Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(test_definition())
                .continuity_store(Arc::new(StubContinuityStore))
                .lease_provider(Arc::new(StubLeaseProvider))
                .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                    "agent:alpha",
                )])))
                .topology_provider(topology.clone())
                .scratch_dir(tmp.path())
                .ephemeral_runtime_store(true)
                .identity_runtime_instance_id("builder-reconcile-readiness-test")
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("initial eager bootstrap should consume the first topology permit"),
    );
    assert!(
        runtime
            .identity_runtime()
            .expect("identity runtime")
            .identity_bootstrap_status()
            .ready
    );

    let reconcile = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.refresh_desired_topology().await }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while topology.entered.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("reconcile should enter the gated topology provider");

    let identity_runtime = runtime.identity_runtime().unwrap();
    let in_flight = identity_runtime.identity_bootstrap_status();
    assert!(!in_flight.complete);
    assert!(
        !in_flight.ready,
        "an in-flight pass must not retain the previous ready snapshot"
    );
    let (_, timed_out) = identity_runtime
        .wait_identity_bootstrap_terminal(Duration::from_millis(50))
        .await;
    assert!(timed_out, "the barrier must wait for the active reconcile");

    permits.add_permits(1);
    reconcile
        .await
        .expect("reconcile task should not panic")
        .expect("reconcile should succeed after the topology gate opens");
    let terminal = identity_runtime.identity_bootstrap_status();
    assert!(terminal.complete);
    assert!(terminal.ready);
    assert!(terminal.error.is_none());

    runtime.shutdown().await;
}

/// A roster refresh abandons the background warm without waiting for the
/// wake it has in flight, which Core finishes on its own: the new pass
/// reaches roster discovery while the old warm's build is still blocked in
/// the host, and nothing the old warm does once that build ends completes
/// the new pass's barrier.
///
/// The row shows first that Core holds the member's wake in flight while the
/// old build is blocked, then lets the old build end and waits until Core
/// has finished that wake (the member's lifecycle has settled) before roster
/// discovery resumes. So the new pass declares the identity with no wake in
/// flight, on a fast host and on a loaded one. What the abandoned warm does
/// after its wake is watched for a window after that end, and the status is
/// read after the window. The row's bounds only catch a hang.
#[tokio::test]
async fn identity_first_superseded_warm_task_cannot_complete_new_reconcile_barrier() {
    /// Long enough for a loaded host; a step that takes this long hangs.
    const BOUND: Duration = Duration::from_mins(1);
    /// How long the row watches for what the abandoned warm does once its
    /// wake has ended. Nothing else can end the barrier inside it, so a
    /// slow host cannot fail the row here.
    const AFTER_THE_WAKE: Duration = Duration::from_millis(250);
    let tmp = tempfile::tempdir().unwrap();
    let roster_permits = Arc::new(tokio::sync::Semaphore::new(1));
    let roster = Arc::new(GatedRosterProvider {
        specs: vec![durable_spec("agent:alpha")],
        entered: AtomicUsize::new(0),
        permits: roster_permits.clone(),
    });
    let build_permits = Arc::new(tokio::sync::Semaphore::new(0));
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits: build_permits.clone(),
        failing_identity: None,
        seated: Some(Mutex::default()),
    });
    let runtime = Arc::new(
        Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(test_definition())
                .continuity_store(Arc::new(StubContinuityStore))
                .lease_provider(Arc::new(StubLeaseProvider))
                .roster_provider(roster.clone())
                .agent_customizer(customizer.clone())
                .scratch_dir(tmp.path())
                .ephemeral_runtime_store(true)
                .identity_runtime_instance_id("builder-reconcile-generation-test")
                .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
                    concurrency: Some(1),
                })
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("initial lazy bootstrap should start background warming"),
    );

    tokio::time::timeout(BOUND, async {
        while customizer.entered.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the original warm task should block inside the build Core's wake asks for");

    let reconcile = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.refresh_desired_topology().await }
    });
    // The new pass abandons the warm: it reaches roster discovery while the
    // old warm's build, inside Core's wake, is still blocked in the host.
    let identity_runtime = runtime.identity_runtime().unwrap();
    tokio::time::timeout(BOUND, async {
        while roster.entered.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the new pass reaches roster discovery without waiting for the warm's build");
    assert_eq!(
        customizer.entered.load(Ordering::SeqCst),
        1,
        "the old warm's build is still blocked in the host"
    );
    let in_flight = identity_runtime.identity_bootstrap_status();
    assert!(!in_flight.complete && !in_flight.ready, "{in_flight:?}");

    // The old warm's build ends while the new pass is still in flight; the
    // wake it belonged to is Core's to finish, and nothing of the abandoned
    // warm writes the new pass's status. The row waits for that wake's end
    // itself, the member's settled lifecycle, not for a length of time.
    //
    // The premise first: Core holds a lifecycle operation of this member in
    // flight while its build is blocked, so the wait below waits for that
    // wake. A name that is no member's is answered "nothing in flight" at
    // once, and the row would go on without having waited.
    let member = meerkat_meta::member_comms_id::mob_member_id("agent:alpha");
    let blocked = runtime
        .mob_handle()
        .wait_member_lifecycle_settled(&member, Duration::ZERO)
        .await
        .expect("Core answers for the member's lifecycle while its wake is blocked");
    assert_eq!(
        blocked,
        meerkat_mob::MemberLifecycleSettlement::StillInFlight,
        "the abandoned warm's wake of the member is in flight while its build is blocked"
    );
    build_permits.add_permits(1);
    let settlement = runtime
        .mob_handle()
        .wait_member_lifecycle_settled(&member, BOUND)
        .await
        .expect("Core answers for the abandoned wake's lifecycle");
    assert_eq!(
        settlement,
        meerkat_mob::MemberLifecycleSettlement::Settled,
        "the wait saw the abandoned warm's wake end, within {BOUND:?} of its build's end"
    );
    // What the abandoned warm does once its wake has ended comes after this
    // point, and a negative needs a window to show in. The barrier wait is
    // that window: the new pass is held at roster discovery, so inside it
    // only a superseded warm could end the wait or write the status. The
    // status is read after the window, where the fault would stand.
    let (_, timed_out) = identity_runtime
        .wait_identity_bootstrap_terminal(AFTER_THE_WAKE)
        .await;
    let still = identity_runtime.identity_bootstrap_status();
    assert!(!still.complete, "{still:?}");
    assert!(
        !still.ready,
        "a superseded warm task must not complete the newer pass: {still:?}"
    );
    assert!(
        timed_out,
        "the new pass must retain ownership of its barrier"
    );

    roster_permits.add_permits(1);
    reconcile
        .await
        .expect("reconcile task should not panic")
        .expect("reconcile should succeed after roster discovery resumes");
    let terminal = identity_runtime.identity_bootstrap_status();
    assert!(terminal.complete && terminal.ready, "{terminal:?}");
    runtime.shutdown().await;
}

/// A pass that declares its identity while Core's wake of the member is still
/// in flight (the earlier pass's warm is inside the build Core's wake asks
/// for) is answered that Core left the declaration to its next apply. The
/// pass settles the identity broken with that cause, and the bootstrap is not
/// ready: that stays. The refusal clears on its own, so the pass's own warm
/// asks Core again once the wake has ended, and the identity reads active and
/// the bootstrap ready with no further pass.
///
/// The order is seeded by the two gates alone: roster discovery resumes while
/// the build is still blocked, and the build is released only after the pass
/// has returned.
#[tokio::test]
async fn a_pass_that_met_a_wake_in_flight_reads_active_by_its_own_warm_once_the_wake_ends() {
    let tmp = tempfile::tempdir().unwrap();
    let alpha = AgentIdentity::parse("agent:alpha").unwrap();
    let roster_permits = Arc::new(tokio::sync::Semaphore::new(1));
    let roster = Arc::new(GatedRosterProvider {
        specs: vec![durable_spec("agent:alpha")],
        entered: AtomicUsize::new(0),
        permits: roster_permits.clone(),
    });
    let build_permits = Arc::new(tokio::sync::Semaphore::new(0));
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits: build_permits.clone(),
        failing_identity: None,
        seated: Some(Mutex::default()),
    });
    let runtime = Arc::new(
        Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(test_definition())
                .continuity_store(Arc::new(StubContinuityStore))
                .lease_provider(Arc::new(StubLeaseProvider))
                .roster_provider(roster.clone())
                .agent_customizer(customizer.clone())
                .scratch_dir(tmp.path())
                .ephemeral_runtime_store(true)
                .identity_runtime_instance_id("builder-pass-met-a-wake-in-flight-test")
                .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
                    concurrency: Some(1),
                })
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("the first lazy pass starts its background warm"),
    );
    tokio::time::timeout(Duration::from_mins(1), async {
        while customizer.entered.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the first warm blocks inside the build Core's wake asks for");
    let reconcile = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.refresh_desired_topology().await }
    });
    let identity_runtime = runtime.identity_runtime().unwrap();
    tokio::time::timeout(Duration::from_mins(1), async {
        while roster.entered.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the new pass reaches roster discovery");

    // Roster discovery resumes while the build is still blocked: the new pass
    // declares the identity while Core's wake of its member is in flight.
    roster_permits.add_permits(1);
    tokio::time::timeout(Duration::from_mins(1), reconcile)
        .await
        .expect("the pass returns while the wake is in flight")
        .expect("the pass does not panic")
        .expect("the pass answers");
    let met = identity_runtime.identity_bootstrap_status();
    let entry = met
        .identities
        .get(&alpha)
        .unwrap_or_else(|| panic!("the pass tracks the identity: {met:?}"));
    assert_eq!(
        (met.complete, met.ready, entry.state),
        (true, false, IdentityBootstrapState::Broken),
        "the pass settles the refused identity broken and is not ready: {met:?}"
    );
    assert!(
        entry.error.is_some(),
        "the broken entry carries the refusal: {met:?}"
    );

    // The build ends and Core finishes the wake. No further pass is made.
    build_permits.add_permits(16);
    let member = meerkat_meta::member_comms_id::mob_member_id("agent:alpha");
    let settled = runtime
        .mob_handle()
        .wait_member_lifecycle_settled(&member, Duration::from_mins(1))
        .await;
    assert!(
        matches!(settled, Ok(meerkat_mob::MemberLifecycleSettlement::Settled)),
        "the wake in flight ends: {settled:?}"
    );
    let healed = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let status = identity_runtime.identity_bootstrap_status();
            if status.ready {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the pass's own warm leaves the identity broken after the wake ended: {:?}",
            identity_runtime.identity_bootstrap_status()
        )
    });
    let entry = &healed.identities[&alpha];
    assert_eq!(
        (entry.state, entry.error.as_deref(), healed.counts.broken),
        (IdentityBootstrapState::Active, None, 0),
        "{healed:?}"
    );
    assert_eq!(
        roster.entered.load(Ordering::SeqCst),
        2,
        "no pass ran after the one that met the wake"
    );
    runtime.shutdown().await;
}

#[tokio::test]
async fn identity_first_lazy_reconcile_serializes_with_foreground_materialization() {
    let tmp = tempfile::tempdir().unwrap();
    let identity = AgentIdentity::parse("agent:alpha").unwrap();
    let original = durable_spec_with_profile(identity.as_str(), "domain");
    let mut replacement = original.clone();
    replacement.profile = meerkat_mob::ProfileName::from("security");
    replacement
        .labels
        .insert("roster_revision".to_string(), "v2".to_string());
    let roster = Arc::new(StubRosterProvider::new(vec![original]));
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    let customizer = Arc::new(GatedCustomizer {
        entered: AtomicUsize::new(0),
        permits: permits.clone(),
        failing_identity: None,
        seated: Some(Mutex::default()),
    });
    let runtime = Arc::new(
        Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(domain_security_definition())
                .continuity_store(Arc::new(StubContinuityStore))
                .lease_provider(Arc::new(StubLeaseProvider))
                .roster_provider(roster.clone())
                .agent_customizer(customizer.clone())
                .scratch_dir(tmp.path())
                .ephemeral_runtime_store(true)
                .identity_runtime_instance_id("builder-lazy-materialize-reconcile-race-test")
                .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("lazy builder should register the original spec"),
    );

    let materialize = tokio::spawn({
        let identity_runtime = runtime.identity_runtime().unwrap().clone();
        let identity = identity.clone();
        async move { identity_runtime.materialize_tracked(&identity).await }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while customizer.entered.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("foreground materialization should capture the original spec");

    roster.set(vec![replacement.clone()]).await;
    let reconcile = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.refresh_desired_topology().await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !reconcile.is_finished(),
        "reconcile must wait for the in-flight identity lifecycle transaction"
    );

    permits.add_permits(1);
    let materialized = tokio::time::timeout(Duration::from_secs(30), materialize)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the materialization completes once its build is let go (customizer entered {} \
                 times)",
                customizer.entered.load(Ordering::SeqCst)
            )
        })
        .expect("materialize task should not panic")
        .expect("original materialization should reach its commit boundary")
        .expect("the materialized member has a delivery scope");
    // The reconcile's declaration moves the identity to another role, and
    // its session lives in memory only (this runtime store is ephemeral):
    // there is nothing to carry to the new role, so Core's declared apply
    // rotates the member onto a fresh session under it, with the build the
    // reconcile composes once the materialization ended (the customizer's
    // next build).
    permits.add_permits(1);
    tokio::time::timeout(Duration::from_secs(30), reconcile)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the reconcile completes once the materialization did (customizer entered {} \
                 times)",
                customizer.entered.load(Ordering::SeqCst)
            )
        })
        .expect("reconcile task should not panic")
        .expect("reconcile should rotate the member onto its new role and install v2 metadata");
    assert_eq!(
        customizer.entered.load(Ordering::SeqCst),
        2,
        "the materialization's build, then the rotation's"
    );

    let identity_runtime = runtime.identity_runtime().unwrap();
    let status = identity_runtime.status(&identity).await.unwrap();
    assert_eq!(status.state, IdentityLifecycleState::Active, "{status:?}");
    assert_ne!(
        status.session_id.as_ref(),
        Some(materialized.session_id()),
        "the rotation seats the member on a fresh session: {status:?}"
    );
    assert_ne!(
        status.generation,
        Some(materialized.generation()),
        "at the identity's next generation: {status:?}"
    );
    assert_eq!(
        status.profile,
        Some(meerkat_mob::ProfileName::from("security"))
    );
    assert_eq!(
        status.labels.get("roster_revision").map(String::as_str),
        Some("v2")
    );
    let bootstrap = identity_runtime.identity_bootstrap_status();
    assert!(bootstrap.complete && bootstrap.ready, "{bootstrap:?}");
    assert_ne!(
        bootstrap.identities[&identity].state,
        IdentityBootstrapState::Broken,
        "{bootstrap:?}"
    );
    let members = runtime.mob_handle().list_members_including_retiring().await;
    assert_eq!(
        members
            .iter()
            .map(|member| member.agent_identity.clone())
            .collect::<Vec<_>>(),
        vec![meerkat_meta::member_comms_id::roster_member_id_for_identity(identity.as_str())],
        "the rotated member is the identity's one member of Core's mob"
    );

    runtime.shutdown().await;
}

/// #404 (a 2026-09-05 production incident): `retire_member` leaves the identity registered in
/// the retired terminal form (`Retiring`), and the next topology refresh no
/// longer lists it. Before the fix `apply_roster_controlled` refused with
/// `InvalidState { operation: "reconcile_roster_remove", state: Retiring }` on
/// every refresh, forever. The exact sequence must converge: the retired
/// identity is removed and the roster snapshot is ready again.
#[tokio::test]
async fn identity_first_retired_identity_is_removed_by_topology_refresh() {
    let tmp = tempfile::tempdir().unwrap();
    let alpha = AgentIdentity::parse("agent:alpha").unwrap();
    let beta = AgentIdentity::parse("agent:beta").unwrap();
    let roster = Arc::new(StubRosterProvider::new(vec![
        durable_spec(alpha.as_str()),
        durable_spec(beta.as_str()),
    ]));
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(roster.clone())
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-retired-identity-removal-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
                concurrency: Some(2),
            })
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("initial background warm should start");
    let identity_runtime = runtime.identity_runtime().unwrap();
    let (ready, timed_out) = identity_runtime
        .wait_identity_bootstrap_terminal(Duration::from_secs(5))
        .await;
    assert!(
        !timed_out && ready.ready,
        "the pass is ready once the roster is seated"
    );
    // The warm runs off the ready path: let it wake the whole roster first.
    wait_until_warmed(&runtime, &[alpha.as_str(), beta.as_str()]).await;

    // Step 1 (retire_member): retire beta through identity authority. The
    // retire releases beta's materialization: beta stays registered and a
    // member of the mob, seated on the same session.
    let beta_session = identity_runtime.status(&beta).await.unwrap().session_id;
    identity_runtime
        .retire_tracked(&beta)
        .await
        .expect("retire beta");
    let retired = identity_runtime.status(&beta).await.unwrap();
    assert_eq!(
        retired.state,
        IdentityLifecycleState::Active,
        "retire leaves the entry registered and seated"
    );
    assert_eq!(retired.session_id, beta_session);
    assert_eq!(
        runtime.mob_handle().member_materialization_for_test(
            &meerkat_meta::member_comms_id::mob_member_id(beta.as_str())
        ),
        Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Dormant),
        "retire releases the member's materialization"
    );

    // Step 2 (topology refresh with the roster no longer listing beta): must
    // converge instead of failing on the Retiring entry.
    roster.set(vec![durable_spec(alpha.as_str())]).await;
    runtime
        .refresh_desired_topology()
        .await
        .expect("a retired identity must be removable by the roster reconciler (#404)");

    assert!(
        identity_runtime.status(&beta).await.is_err(),
        "the retired entry must be gone after the refresh"
    );
    let registered = identity_runtime
        .statuses()
        .await
        .expect("the status views read Core")
        .into_iter()
        .map(|status| status.identity)
        .collect::<Vec<_>>();
    assert_eq!(registered, vec![alpha.clone()]);
    let bootstrap = identity_runtime.identity_bootstrap_status();
    assert!(
        bootstrap.complete && bootstrap.ready,
        "the reduced roster must report ready: {bootstrap:?}"
    );

    // A second refresh (refreshes repeat indefinitely) is a no-op, not an error.
    runtime
        .refresh_desired_topology()
        .await
        .expect("subsequent refreshes keep converging");

    runtime.shutdown().await;
}

#[tokio::test]
async fn identity_first_lazy_reconcile_retires_members_removed_from_roster() {
    let tmp = tempfile::tempdir().unwrap();
    let alpha = AgentIdentity::parse("agent:alpha").unwrap();
    let beta = AgentIdentity::parse("agent:beta").unwrap();
    let roster = Arc::new(StubRosterProvider::new(vec![
        durable_spec(alpha.as_str()),
        durable_spec(beta.as_str()),
    ]));
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(roster.clone())
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-lazy-roster-removal-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
                concurrency: Some(2),
            })
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("initial background warm should start");
    let identity_runtime = runtime.identity_runtime().unwrap();
    let (ready, timed_out) = identity_runtime
        .wait_identity_bootstrap_terminal(Duration::from_secs(5))
        .await;
    assert!(
        !timed_out && ready.ready,
        "the pass is ready once the roster is seated"
    );
    // The warm runs off the ready path: let it wake the whole roster first.
    wait_until_warmed(&runtime, &[alpha.as_str(), beta.as_str()]).await;

    roster.set(vec![durable_spec(alpha.as_str())]).await;
    runtime
        .refresh_desired_topology()
        .await
        .expect("reduced roster reconcile should succeed");

    let registered = identity_runtime
        .statuses()
        .await
        .expect("the status views read Core")
        .into_iter()
        .map(|status| status.identity)
        .collect::<Vec<_>>();
    assert_eq!(registered, vec![alpha.clone()]);
    assert!(identity_runtime.status(&beta).await.is_err());
    let bootstrap = identity_runtime.identity_bootstrap_status();
    assert!(bootstrap.complete && bootstrap.ready);
    assert_eq!(
        bootstrap.identities.keys().cloned().collect::<Vec<_>>(),
        vec![alpha]
    );
    assert!(
        runtime
            .mob_handle()
            .list_members_including_retiring()
            .await
            .iter()
            .all(|member| !member.agent_identity.as_str().contains("beta")),
        "removed roster identity must not retain a lower-plane embodiment"
    );

    runtime.shutdown().await;
}

#[tokio::test]
async fn identity_bootstrap_status_tracks_reset_retire_materialize_and_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let identity = AgentIdentity::parse("agent:alpha").unwrap();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(LocalContinuityStore::in_memory().unwrap()))
            .lease_provider(Arc::new(
                meerkat_meta::identity_first::LocalLeaseProvider::new(),
            ))
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                identity.as_str(),
            )])))
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-bootstrap-lifecycle-status-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyWithBackgroundWarm {
                concurrency: Some(1),
            })
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("background-warm builder should start");
    let identity_runtime = runtime.identity_runtime().unwrap();
    let (ready, timed_out) = identity_runtime
        .wait_identity_bootstrap_terminal(Duration::from_secs(5))
        .await;
    assert!(!timed_out && ready.ready);
    // The warm runs off the ready path: let it wake the identity first.
    wait_until_warmed(&runtime, &[identity.as_str()]).await;

    identity_runtime
        .reset_tracked(&identity)
        .await
        .expect("reset should complete");
    assert_eq!(
        identity_runtime.identity_bootstrap_status().identities[&identity].state,
        IdentityBootstrapState::Active
    );
    assert!(identity_runtime.identity_bootstrap_status().ready);
    let reset_session = identity_runtime
        .status(&identity)
        .await
        .unwrap()
        .session_id
        .expect("the reset seats the identity on its fresh session");

    // A retire releases the identity's materialization: it stays a member,
    // seated on the same session, so it stays active and the snapshot ready.
    identity_runtime
        .retire_tracked(&identity)
        .await
        .expect("retire should complete");
    let retired = identity_runtime.identity_bootstrap_status();
    assert!(retired.ready, "{retired:?}");
    assert_eq!(
        retired.identities[&identity].state,
        IdentityBootstrapState::Active
    );
    let status = identity_runtime.status(&identity).await.unwrap();
    assert_eq!(status.state, IdentityLifecycleState::Active);
    assert_eq!(status.session_id, Some(reset_session));

    identity_runtime
        .respawn_tracked(&identity)
        .await
        .expect("respawn after retire should materialize the identity on its session");
    assert!(identity_runtime.identity_bootstrap_status().ready);

    runtime.shutdown().await;

    // Deletion has its own bootstrap-projection contract. Keep this half on a
    // lazy identity that was seated and never materialized, so it does not
    // depend on the upstream MobMachine Running-authority recovery defect
    // exercised by a rapid retire -> respawn -> delete sequence.
    let delete_tmp = tempfile::tempdir().unwrap();
    let delete_identity = AgentIdentity::parse("agent:delete").unwrap();
    let delete_runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(LocalContinuityStore::in_memory().unwrap()))
            .lease_provider(Arc::new(
                meerkat_meta::identity_first::LocalLeaseProvider::new(),
            ))
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                delete_identity.as_str(),
            )])))
            .scratch_dir(delete_tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-bootstrap-delete-status-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("lazy builder should seat the delete target without materializing it");
    let delete_identity_runtime = delete_runtime.identity_runtime().unwrap();
    let seated_session = delete_identity_runtime
        .status(&delete_identity)
        .await
        .unwrap()
        .session_id
        .expect("the lazy build seats the identity on a session");

    // The lazy build seated the identity, so a delete starts its fresh life
    // as one Core rotation: Core seats it at the next generation on a new
    // session and materializes nothing. Since 0.9.4 a delete never
    // unregisters the identity.
    let deleted_binding = delete_identity_runtime
        .delete_identity_tracked(&delete_identity)
        .await
        .expect("delete should complete")
        .expect("a seated identity's delete answers its fresh binding");
    assert_eq!(deleted_binding.generation().get(), 1);
    let fresh_session = deleted_binding
        .session_id()
        .cloned()
        .expect("the fresh life is bound to a session");
    assert_ne!(fresh_session, seated_session);
    let deleted = delete_identity_runtime.identity_bootstrap_status();
    assert!(deleted.ready, "{deleted:?}");
    assert_eq!(
        deleted.identities[&delete_identity].state,
        IdentityBootstrapState::Active
    );
    let status = delete_identity_runtime
        .status(&delete_identity)
        .await
        .expect("a deleted identity stays registered");
    assert_eq!(status.state, IdentityLifecycleState::Active);
    assert_eq!(status.session_id, Some(fresh_session));
    assert_eq!(
        delete_runtime.mob_handle().member_materialization_for_test(
            &meerkat_meta::member_comms_id::mob_member_id(delete_identity.as_str())
        ),
        Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Dormant),
        "a delete materializes nothing"
    );

    delete_runtime.shutdown().await;
}

#[tokio::test]
async fn identity_first_reconcile_provider_failure_is_terminal_and_not_ready() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(FailAfterFirstRosterProvider {
                specs: vec![durable_spec("agent:alpha")],
                calls: AtomicUsize::new(0),
            }))
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-reconcile-failure-status-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("initial bootstrap should succeed");

    let error = runtime
        .refresh_desired_topology()
        .await
        .expect_err("the second roster call should fail");
    assert!(error.to_string().contains("injected reconcile failure"));

    let status = runtime
        .identity_runtime()
        .expect("identity runtime")
        .identity_bootstrap_status();
    assert!(status.complete);
    assert!(!status.ready);
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|error| error.contains("injected reconcile failure")),
        "pass-level failure should be observable: {status:?}"
    );

    runtime.shutdown().await;
}

/// A lazy topology refresh keeps every roster identity seated and wires
/// them, and materializes and hydrates none.
#[tokio::test]
async fn identity_first_builder_lazy_topology_refresh_materializes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let specs = vec![durable_spec("agent:a"), durable_spec("agent:b")];
    let records = specs
        .iter()
        .map(|spec| {
            (
                spec.identity.clone(),
                continuity_record(spec.identity.as_str()),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let continuity_store = Arc::new(CountingReadyContinuityStore::new(records));
    let topology = Arc::new(StubTopologyProvider {
        edges: Arc::new(tokio::sync::Mutex::new(vec![
            ManagedPeerEdge::new(
                AgentIdentity::parse("agent:a").unwrap(),
                AgentIdentity::parse("agent:b").unwrap(),
            )
            .unwrap(),
        ])),
    });

    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(continuity_store.clone())
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(StubRosterProvider::new(specs)))
            .topology_provider(topology)
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-lazy-refresh-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("lazy builder should bootstrap");

    runtime
        .refresh_desired_topology()
        .await
        .expect("lazy refresh should succeed");

    assert_eq!(
        continuity_store.load_snapshot_calls(),
        0,
        "lazy topology refresh must not hydrate snapshots"
    );
    let handle = runtime.mob_handle();
    assert_eq!(
        handle.list_members_including_retiring().await.len(),
        2,
        "every roster identity stays a member of the mob"
    );
    for identity in ["agent:a", "agent:b"] {
        assert_eq!(
            handle.member_materialization_for_test(&meerkat_meta::member_comms_id::mob_member_id(
                identity
            )),
            Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Dormant),
            "lazy topology refresh must not materialize {identity}"
        );
    }
    let status = runtime
        .identity_runtime()
        .unwrap()
        .status(&AgentIdentity::parse("agent:a").unwrap())
        .await
        .unwrap();
    assert_eq!(status.state, IdentityLifecycleState::Active);
}

/// A lazy build seats the whole ops-shaped roster, so a flow started on the
/// raw `MobHandle` reaches every identity: its steps' deliveries wake the
/// members, and nothing is materialized before the flow starts.
#[tokio::test]
async fn identity_first_builder_lazy_run_flow_reaches_the_seated_ops_shaped_roster() {
    let tmp = tempfile::tempdir().unwrap();
    let specs = vec![
        durable_spec("review:singleton"),
        durable_spec("initiative:alpha"),
        durable_spec("initiative:beta"),
    ];
    let topology = Arc::new(StubTopologyProvider {
        edges: Arc::new(tokio::sync::Mutex::new(vec![
            ManagedPeerEdge::new(
                AgentIdentity::parse("review:singleton").unwrap(),
                AgentIdentity::parse("initiative:alpha").unwrap(),
            )
            .unwrap(),
            ManagedPeerEdge::new(
                AgentIdentity::parse("review:singleton").unwrap(),
                AgentIdentity::parse("initiative:beta").unwrap(),
            )
            .unwrap(),
        ])),
    });

    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(review_flow_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(StubRosterProvider::new(specs)))
            .topology_provider(topology)
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-lazy-flow-test")
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("lazy builder should bootstrap");

    let handle = runtime.mob_handle();
    assert_eq!(
        handle.list_members_including_retiring().await.len(),
        3,
        "a lazy build seats the whole roster"
    );
    for identity in ["review:singleton", "initiative:alpha", "initiative:beta"] {
        assert_eq!(
            handle.member_materialization_for_test(&meerkat_meta::member_comms_id::mob_member_id(
                identity
            )),
            Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Dormant),
            "a lazy build materializes no member before the flow starts: {identity}"
        );
    }

    // Embedded applications hold the raw MobHandle. The
    // identity-first barrier must therefore be installed on that handle,
    // rather than living only in Meta's JSON-RPC wrapper.
    let run_id = runtime
        .mob_handle()
        .run_flow(
            meerkat_mob::FlowId::from("review_cycle"),
            json!({ "source": "ops" }),
        )
        .await
        .expect("a direct MobHandle flow should start over the seated identities");

    // Returning a run id is not sufficient: the production failure returned
    // one and then remained Running forever with no admitted turn. Require the
    // flow kernel to actually record its first step transition.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let run = runtime
            .mob_handle()
            .flow_status(run_id.clone())
            .await
            .expect("flow status query")
            .expect("flow run should exist");
        if !run.step_ledger.is_empty() || !run.failure_ledger.is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "flow {run_id} started but never admitted a turn: status={:?}",
            run.status
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let members = runtime.mob_handle().list_members_including_retiring().await;
    // meerkat 0.7: roster member ids are comms-safe encodings of the public
    // runtime-id aliases (MemberCommsName rejects ":"); the wire projection
    // (member_entry_to_json) decodes back to the alias space asserted below.
    let member_ids = members
        .iter()
        .map(|member| {
            meerkat_meta::mob_handle_runtime::member_entry_to_json(member)["agent_identity"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        member_ids.len(),
        3,
        "the flow must reach the full review roster, got {member_ids:?}"
    );
    // The DURABLE identities, not the old rt:{identity}:{generation} aliases.
    // Since the stable-identity lowering the roster is keyed by the durable
    // identity and an AgentRuntimeId is per-incarnation binding detail, so a
    // roster keyed by the alias could not survive a respawn - which is the
    // defect this branch exists to fix. A fixture still naming the alias
    // asserts the contract that was replaced.
    for expected in ["review:singleton", "initiative:alpha", "initiative:beta"] {
        assert!(
            member_ids.iter().any(|member_id| member_id == expected),
            "expected member {expected}, got {member_ids:?}"
        );
    }

    let identity_runtime = runtime.identity_runtime().unwrap();
    for identity in ["review:singleton", "initiative:alpha", "initiative:beta"] {
        assert_eq!(
            identity_runtime
                .status(&AgentIdentity::parse(identity).unwrap())
                .await
                .unwrap()
                .state,
            IdentityLifecycleState::Active
        );
    }
}

#[tokio::test]
async fn identity_first_builder_refreshes_desired_topology_from_providers() {
    let tmp = tempfile::tempdir().unwrap();
    let roster = Arc::new(StubRosterProvider::new(vec![
        durable_spec("agent:alpha"),
        durable_spec("agent:beta"),
    ]));
    let edges = Arc::new(tokio::sync::Mutex::new(vec![
        ManagedPeerEdge::new(
            AgentIdentity::parse("agent:alpha").unwrap(),
            AgentIdentity::parse("agent:beta").unwrap(),
        )
        .unwrap(),
    ]));

    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(roster)
            .topology_provider(Arc::new(StubTopologyProvider {
                edges: edges.clone(),
            }))
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("builder should bootstrap identity-first runtime");

    edges.lock().await.clear();
    let result = runtime
        .refresh_desired_topology()
        .await
        .expect("refresh should succeed")
        .expect("identity-first context should be present");
    assert!(result.managed_edges.is_empty());
}

// ===========================================================================
// Task 1.15: Legacy surface preservation (REQ-31)
// ===========================================================================

#[test]
fn identity_first_builder_legacy_types_still_compile() {
    // AgentDiscoverySpec is still usable
    let _spec = meerkat_meta::types::AgentDiscoverySpec {
        profile: "default".to_string(),
        meerkat_id: "agent-1".to_string(),
        labels: None,
        context: None,
        additional_instructions: vec![],
        resume_session_id: None,
    };

    // DiscoverySpec is still usable
    let _disc = meerkat_meta::types::DiscoverySpec {
        namespace: "test".to_string(),
        modules: vec![],
    };
}

#[test]
fn identity_first_builder_legacy_adapter_still_works() {
    let spec = meerkat_meta::types::AgentDiscoverySpec {
        profile: "default".to_string(),
        meerkat_id: "triage:main".to_string(),
        labels: None,
        context: None,
        additional_instructions: vec![],
        resume_session_id: Some("old-session-123".to_string()),
    };
    let durable = meerkat_meta::identity_first::agent_discovery_to_durable(&spec).unwrap();
    assert_eq!(durable.identity.as_str(), "triage:main");
}

// ===========================================================================
// Regression: external (peer-only) member restore must carry a generated
// owner binding on meerkat 0.7.1
// ===========================================================================

/// meerkat 0.7.1 `MultiBackendProvisioner::provision_member` fails external
/// peer-only members closed unless the spawn carries a generated owner
/// binding (owner bridge session + ops registry). The identity-first restore
/// path used plain `MobHandle::spawn_spec`, so real-target bootstrap (e.g.
/// the 004-mdm-console-pack real-target smoke) died with
/// "external peer-only member operation requires generated owner binding"
/// before touching the external backend at all.
///
/// This definition deliberately has no `[backend.external]`, so an
/// owner-bound spawn deterministically fails *later* — at the provisioner's
/// "external backend is not configured" check, which sits past the
/// owner-binding gate — without any network I/O.
#[tokio::test]
async fn identity_first_external_member_restore_supplies_generated_owner_binding() {
    let tmp = tempfile::tempdir().unwrap();
    let mut spec = durable_spec("agent:target");
    spec.backend = Some(meerkat_mob::MobBackendKind::External);
    spec.binding = Some(
        serde_json::from_value(serde_json::json!({
            "kind": "external",
            "address": "tcp://127.0.0.1:4777",
            "bootstrap_token": "regression-test-token",
            "identity": {
                "kind": "ed25519_public_key",
                "public_key": "ed25519:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="
            }
        }))
        .expect("wire binding"),
    );
    let roster = Arc::new(StubRosterProvider::new(vec![spec]));

    // meerkat 0.8.22 / mobkit 0.8.16 pair (1ff4c8ca park-as-Broken): a
    // member-attributable restore failure parks only that identity as typed
    // Broken and can never abort the build. The invariant this test guards -
    // the spawn passes the owner-binding gate and reaches the external-backend
    // check - now surfaces in the Broken detail instead of the build error.
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(roster)
            .scratch_dir(tmp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("builder-external-owner-binding-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("external misconfiguration is a per-member Broken park, not a build failure");

    let identity_runtime = runtime.identity_runtime().expect("identity runtime");
    let (status, timed_out) = identity_runtime
        .wait_identity_bootstrap_terminal(Duration::from_secs(5))
        .await;
    assert!(!timed_out, "Broken park is a terminal bootstrap outcome");
    assert!(status.complete);
    assert_eq!(status.counts.broken, 1);
    let target = status
        .identities
        .get(&AgentIdentity::parse("agent:target").unwrap())
        .expect("target bootstrap entry");
    assert_eq!(target.state, IdentityBootstrapState::Broken);
    let err = target.error.as_deref().unwrap_or_default();
    assert!(
        !err.contains("requires generated owner binding"),
        "identity-first restore must spawn external members with a generated owner context, got: {err}"
    );
    assert!(
        err.contains("external backend is not configured"),
        "expected the spawn to pass the owner-binding gate and reach the external-backend check, got: {err}"
    );

    runtime.shutdown().await;
}

// ===========================================================================
// M4: the composite storage-provider seam (one remote bundle)
// ===========================================================================

/// `storage_provider()` subsumes the per-slot seams: supplying both is a
/// typed conflict; it also requires an identity-first roster and a realm
/// path root.
#[tokio::test]
async fn builder_storage_provider_validation_matrix() {
    let tmp = tempfile::tempdir().unwrap();

    let builder = UnifiedRuntimeBuilder::default()
        .storage_provider(Arc::new(meerkat_meta::DiskMetaStorageProvider))
        .continuity_store(Arc::new(StubContinuityStore))
        .lease_provider(Arc::new(StubLeaseProvider))
        .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
        .persistent_state(tmp.path());
    Box::pin(assert_build_err_contains(builder, "continuity_store()")).await;

    let builder = UnifiedRuntimeBuilder::default()
        .storage_provider(Arc::new(meerkat_meta::DiskMetaStorageProvider))
        .persistent_state(tmp.path());
    Box::pin(assert_build_err_contains(builder, "roster_provider")).await;

    let builder = UnifiedRuntimeBuilder::default()
        .storage_provider(Arc::new(meerkat_meta::DiskMetaStorageProvider))
        .roster_provider(Arc::new(StubRosterProvider::new(vec![])));
    Box::pin(assert_build_err_contains(builder, "path root")).await;
}

/// Injecting both typed blob forms is a conflict — one store, one form.
#[tokio::test]
async fn builder_rejects_both_blob_injection_forms() {
    let tmp = tempfile::tempdir().unwrap();
    let builder = UnifiedRuntimeBuilder::default()
        .blob_store(Arc::new(meerkat_store::FsBlobStore::new(
            tmp.path().join("blobs"),
        )))
        .binary_blob_store(Arc::new(
            meerkat_meta::blob_store::ObjectStoreBlobStore::memory(),
        ));
    Box::pin(assert_build_err_contains(builder, "binary_blob_store()")).await;
}

/// A build that takes its stores from Meta's own disk storage provider runs
/// the agent memory store's first start's step, as a build over the bundled
/// store does: that provider's agent memory is the same store under the
/// same state directory. A store that holds notes under a temporary
/// council participant's name and under a shared member's name, and no
/// marker of the step (as an earlier release leaves it), is opened by such
/// a build: when the build returns, the participant's name's notes are set
/// aside and the shared member's are as they were.
#[tokio::test(flavor = "multi_thread")]
async fn a_build_over_the_disk_storage_provider_sets_notes_aside_before_it_returns() {
    fn files_named(root: &std::path::Path, name: &str, found: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files_named(&path, name, found);
            } else if path.file_name().is_some_and(|file| file == name) {
                found.push(path);
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    // One mob for both builds: the second build opens the first's state.
    let mob_id = unique_builder_mob_id();
    let build = |instance: &'static str| {
        let state = state.clone();
        let definition = test_definition_with_id(&mob_id);
        async move {
            Box::pin(
                UnifiedRuntimeBuilder::default()
                    .definition(definition)
                    .storage_provider(Arc::new(meerkat_meta::DiskMetaStorageProvider))
                    .persistent_state(state)
                    .persistent_agent_memory_stack(
                        AgentMemoryConfig::default(),
                        meerkat_meta::memory_wiring::MemoryEnginesConfig::default(),
                    )
                    .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
                    .identity_runtime_instance_id(instance)
                    .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                    .build(),
            )
            .await
            .expect("a build over the disk storage provider with agent memory")
        }
    };

    let runtime = build("disk-provider-first-start-1").await;
    let store = runtime
        .memory_panel_store()
        .expect("the build registers the memory panel's store");
    for (name, title, body) in [
        ("council-p1", "Participant fact", "PARTICIPANT-KEPT"),
        ("helper", "Helper fact", "HELPER-KEPT"),
    ] {
        store
            .remember_authored(
                &meerkat_meta::MemoryScope::Identity {
                    realm: "default".to_string(),
                    identity: name.to_string(),
                },
                meerkat_meta::NewMemoryRecord {
                    kind: meerkat_meta::MemoryKind::Fact,
                    title: title.to_string(),
                    description: String::new(),
                    body: body.to_string(),
                    tags: vec![],
                    evidence: vec![],
                    verification: None,
                },
                meerkat_meta::memory::MemoryAuthor::Agent {
                    identity: name.to_string(),
                },
            )
            .await
            .expect("store a note");
    }
    drop(store);
    runtime.shutdown().await;
    drop(runtime);

    // As an earlier release leaves the store: without the step's marker.
    let mut realm_files = Vec::new();
    files_named(&state, "default.sqlite3", &mut realm_files);
    assert_eq!(
        realm_files.len(),
        1,
        "one memory realm file: {realm_files:?}"
    );
    let db = rusqlite::Connection::open(&realm_files[0]).expect("the realm's store file");
    let removed = db
        .execute(
            "DELETE FROM audit WHERE stage_token LIKE 'set-aside-first-start/%'",
            [],
        )
        .expect("remove the marker");
    assert_eq!(
        removed, 1,
        "the first build ran the step and left its marker"
    );
    drop(db);

    let runtime = build("disk-provider-first-start-2").await;
    let store = runtime
        .memory_panel_store()
        .expect("the build registers the memory panel's store");
    let page = store
        .records_page("default", None, None, None, 16, None)
        .await
        .expect("the store's records");
    let mut notes: Vec<(String, &str, String)> = page
        .records
        .into_iter()
        .map(|record| {
            (
                record.scope.key().to_string(),
                record.status.kind_str(),
                record.body,
            )
        })
        .collect();
    notes.sort();
    assert_eq!(
        notes,
        [
            ("helper".to_string(), "active", "HELPER-KEPT".to_string()),
            (
                "set-aside/council-p1".to_string(),
                "tombstoned",
                "PARTICIPANT-KEPT".to_string()
            ),
        ],
        "the build returned with the participant's name's notes set aside"
    );
    drop(store);
    runtime.shutdown().await;
}

/// A build whose first start's step cannot run fails, and nothing in the
/// agent memory store is changed. Here the store refuses the step (a note
/// under a temporary council participant's name whose stored provenance
/// cannot be read): the build fails with "agent memory could not be
/// prepared: the agent memory store refused the step (...); nothing was
/// changed; start again, or start without agent memory (configure no
/// `agent_memory`)", the note is where it was, and no marker is written.
#[tokio::test(flavor = "multi_thread")]
async fn a_build_whose_first_start_step_cannot_run_fails_and_changes_nothing() {
    fn files_named(root: &std::path::Path, name: &str, found: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files_named(&path, name, found);
            } else if path.file_name().is_some_and(|file| file == name) {
                found.push(path);
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    // One mob for both builds: the second build opens the first's state.
    let mob_id = unique_builder_mob_id();
    let builder = |instance: &'static str| {
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .storage_provider(Arc::new(meerkat_meta::DiskMetaStorageProvider))
            .persistent_state(state.clone())
            .persistent_agent_memory_stack(
                AgentMemoryConfig::default(),
                meerkat_meta::memory_wiring::MemoryEnginesConfig::default(),
            )
            .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
            .identity_runtime_instance_id(instance)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
    };

    let runtime = Box::pin(builder("refused-first-start-1").build())
        .await
        .expect("a build over the disk storage provider with agent memory");
    let store = runtime
        .memory_panel_store()
        .expect("the build registers the memory panel's store");
    let note = store
        .remember_authored(
            &meerkat_meta::MemoryScope::Identity {
                realm: "default".to_string(),
                identity: "council-p1".to_string(),
            },
            meerkat_meta::NewMemoryRecord {
                kind: meerkat_meta::MemoryKind::Fact,
                title: "Participant fact".to_string(),
                description: String::new(),
                body: "PARTICIPANT-KEPT".to_string(),
                tags: vec![],
                evidence: vec![],
                verification: None,
            },
            meerkat_meta::memory::MemoryAuthor::Agent {
                identity: "council-p1".to_string(),
            },
        )
        .await
        .expect("store a note")
        .memory_id;
    drop(store);
    runtime.shutdown().await;
    drop(runtime);

    // As an earlier release leaves the store (no marker of the step), with
    // one note the store cannot read back.
    let mut realm_files = Vec::new();
    files_named(&state, "default.sqlite3", &mut realm_files);
    assert_eq!(
        realm_files.len(),
        1,
        "one memory realm file: {realm_files:?}"
    );
    let db = rusqlite::Connection::open(&realm_files[0]).expect("the realm's store file");
    db.execute(
        "DELETE FROM audit WHERE stage_token LIKE 'set-aside-first-start/%'",
        [],
    )
    .expect("remove the marker");
    db.execute(
        "UPDATE records SET provenance = 'not a provenance' WHERE memory_id = ?1",
        [&note],
    )
    .expect("make the note unreadable");
    let stored = |db: &rusqlite::Connection| -> (String, String, String, i64) {
        let (scope_key, status, provenance): (String, String, String) = db
            .query_row(
                "SELECT scope_key, status_kind, provenance FROM records WHERE memory_id = ?1",
                [&note],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("the note is in the store");
        let audit_rows = db
            .query_row("SELECT COUNT(*) FROM audit", [], |row| row.get(0))
            .expect("count the audit rows");
        (scope_key, status, provenance, audit_rows)
    };
    let before = stored(&db);
    assert_eq!(before.0, "council-p1", "{before:?}");
    drop(db);

    let refused = match Box::pin(builder("refused-first-start-2").build()).await {
        Err(error) => error.to_string(),
        Ok(_) => panic!("the build whose step cannot run succeeded"),
    };
    assert!(
        refused.contains(
            "agent memory could not be prepared: the agent memory store refused the step ("
        ) && refused.contains(
            "; nothing was changed; start again, or start without agent memory (configure no \
             `agent_memory`)"
        ),
        "{refused}"
    );

    let db = rusqlite::Connection::open(&realm_files[0]).expect("the realm's store file");
    assert_eq!(
        stored(&db),
        before,
        "the refused build changed nothing in the store"
    );
}

/// The full provider-backed build: the disk bundle supplies the identity
/// substrate and every Meta slot through the single seam, the runtime
/// boots, and the per-slot census reports the provider's stores.
#[tokio::test]
async fn builder_storage_provider_full_build_over_disk_bundle() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .storage_provider(Arc::new(meerkat_meta::DiskMetaStorageProvider))
            .persistent_state(tmp.path())
            .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
            .identity_runtime_instance_id("builder-storage-provider-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("a provider-backed identity-first build must boot");

    let storage = runtime
        .resolved_storage()
        .expect("provider-backed build records the storage census");
    assert!(
        storage.slots.iter().any(|slot| {
            slot.durability.domain() == "schedule"
                && slot.backend.contains("storage provider 'disk'")
                && slot
                    .durability
                    .declaration()
                    .expect("declared slot")
                    .resolution
                    == meerkat_core::DurabilityResolution::Persistent
        }),
        "the provider's schedule declaration must be census-visible verbatim, got: {:?}",
        storage.slots
    );
    // Sessions live in Core's own session store on `runtime.sqlite` under
    // the state directory: the disk bundle's meerkat level is the local
    // composition, so its continuity store holds identity records only.
    assert!(
        storage.slots.iter().any(|slot| {
            slot.durability.domain() == "sessions"
                && slot.backend == "SqliteSessionStore"
                && slot.detail.as_deref()
                    == Some("builder-opened SQLite store under the state directory")
                && slot
                    .durability
                    .declaration()
                    .expect("declared slot")
                    .resolution
                    == meerkat_core::DurabilityResolution::Persistent
        }),
        "sessions must live in Core's SQLite store under the state directory, got: {:?}",
        storage.slots
    );
    assert!(
        tmp.path()
            .join(meerkat_meta::storage_layout::RUNTIME_DB_FILE_NAME)
            .exists(),
        "the disk bundle's sessions database must exist under the state directory"
    );
    // The provider-only domains flow into the census instead of vanishing
    // after fail-closed validation.
    for domain in [
        "continuity",
        "console",
        "metadata",
        "event_log",
        "agent_memory",
    ] {
        assert!(
            storage
                .slots
                .iter()
                .any(|slot| slot.durability.domain() == domain),
            "provider-declared domain '{domain}' must be census-visible, got: {:?}",
            storage.slots
        );
    }
    // The disk provider's meerkat level IS the local composition: runtime
    // and workgraph stay on the flat local files, and no nested meerkat
    // realm is materialized under the state dir.
    assert!(
        storage.slots.iter().any(|slot| {
            slot.durability.domain() == "runtime" && slot.backend.contains("SqliteRuntimeStore")
        }),
        "the disk bundle keeps the local runtime store, got: {:?}",
        storage.slots
    );
    assert!(
        !tmp.path()
            .join(meerkat_meta::storage_provider::DEFAULT_MEERKAT_LEVEL_REALM_ID)
            .join("realm_manifest.json")
            .exists()
    );

    runtime.shutdown().await;
}

struct StubRemoteMeerkatProvider {
    opened: Arc<AtomicBool>,
    /// The realm every open was keyed by (the backend's actual selection).
    realms: Arc<Mutex<Vec<String>>>,
    /// A directory for a whole-blob (non-incremental) realm session store;
    /// `None` keeps the incremental in-memory one.
    whole_blob_sessions: Option<std::path::PathBuf>,
}

#[async_trait]
impl meerkat::storage_provider::RealmStorageProvider for StubRemoteMeerkatProvider {
    fn name(&self) -> &'static str {
        "stub-bundle"
    }

    async fn open(
        &self,
        ctx: &meerkat::storage_provider::RealmOpenContext,
    ) -> Result<meerkat::storage_provider::RealmStoreSet, meerkat::PersistenceError> {
        self.opened.store(true, Ordering::SeqCst);
        self.realms
            .lock()
            .unwrap()
            .push(ctx.locator.realm.as_str().to_string());
        let session_store: Arc<dyn meerkat::SessionStore> = match &self.whole_blob_sessions {
            Some(dir) => Arc::new(meerkat_store::JsonlStore::new(dir.clone())),
            None => Arc::new(meerkat_store::MemoryStore::new()),
        };
        Ok(meerkat::storage_provider::RealmStoreSet {
            session_store,
            runtime_store: Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            // Durable jobs (meerkat 0.8.8) added a job store to the set.
            job_store: Arc::new(meerkat::MemoryDetachedJobStore::new()),
            schedule_store: Arc::new(meerkat_schedule::MemoryScheduleStore::new()),
            workgraph_store: Arc::new(meerkat::MemoryWorkGraphStore::new()),
            blob_store: Arc::new(meerkat_store::MemoryBlobStore::new()),
            artifact_store: Arc::new(meerkat_store::MemoryArtifactStore::new()),
            store_path: ctx.paths.root.clone(),
            projection_root: None,
            durability: [
                "sessions",
                "runtime",
                "jobs",
                "schedule",
                "workgraph",
                "blobs",
                "artifacts",
            ]
            .iter()
            .map(|domain| {
                meerkat_core::DurabilityDeclaration::durable(
                    domain,
                    meerkat_core::DurabilityResolution::DeclaredEphemeral,
                )
            })
            .collect(),
        })
    }
}

struct StubBundleProvider {
    meerkat: StubRemoteMeerkatProvider,
}

#[async_trait]
impl meerkat_meta::MetaStorageProvider for StubBundleProvider {
    fn name(&self) -> &'static str {
        "stub-bundle"
    }

    async fn open_realm(
        &self,
        ctx: &meerkat_meta::MetaRealmOpenContext,
    ) -> Result<meerkat_meta::MetaRealmStoreSet, meerkat_meta::MetaStorageProviderError> {
        let set = meerkat_meta::MetaRealmStoreSet {
            continuity_store: Arc::new(StubContinuityStore),
            lease_authority: meerkat_meta::MetaLeaseAuthority::FencingFloor(0),
            event_log_store: None,
            console_log_store: Arc::new(meerkat_meta::InMemoryConsoleLogStore::new()),
            metadata_store: Arc::new(meerkat_meta::InMemoryMetadataStore::new()),
            blob_store: Arc::new(meerkat_meta::blob_store::ObjectStoreBlobStore::memory()),
            agent_memory_provider: None,
            schedule_store: Arc::new(meerkat_schedule::MemoryScheduleStore::new()),
            durability: meerkat_meta::REQUIRED_META_DURABILITY_DOMAINS
                .iter()
                .map(|domain| {
                    meerkat_core::DurabilityDeclaration::durable(
                        domain,
                        meerkat_core::DurabilityResolution::DeclaredEphemeral,
                    )
                })
                .collect(),
        };
        meerkat_meta::enforce_fail_closed_store_set(&set, ctx)?;
        Ok(set)
    }

    fn meerkat_provider(&self) -> &dyn meerkat::storage_provider::RealmStorageProvider {
        &self.meerkat
    }
}

/// M4b: a non-disk composite provider's meerkat-level bundle is genuinely
/// opened through `meerkat_provider()` — runtime and workgraph authority
/// land in the provider's backend instead of local files — and the
/// provider's durability declarations flow to the census verbatim (an
/// explicitly-ephemeral schedule slot must not be labeled persistent).
#[tokio::test]
async fn builder_storage_provider_routes_meerkat_level_bundle_and_census() {
    let tmp = tempfile::tempdir().unwrap();
    let opened = Arc::new(AtomicBool::new(false));
    let provider = Arc::new(StubBundleProvider {
        meerkat: StubRemoteMeerkatProvider {
            opened: opened.clone(),
            realms: Arc::new(Mutex::new(Vec::new())),
            whole_blob_sessions: None,
        },
    });
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .storage_provider(provider)
            .meerkat_level_realm(meerkat_meta::MeerkatLevelRealmDeclaration::Fresh)
            .scratch_dir(tmp.path())
            .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
            .identity_runtime_instance_id("builder-storage-provider-bundle-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("a non-disk provider-backed scratch build must boot");

    assert!(
        opened.load(Ordering::SeqCst),
        "the composition must open the provider's meerkat-level bundle"
    );
    assert!(
        tmp.path()
            .join(meerkat_meta::storage_provider::DEFAULT_MEERKAT_LEVEL_REALM_ID)
            .join("realm_manifest.json")
            .exists(),
        "the meerkat-level realm must be pinned under the provider's name"
    );

    let storage = runtime
        .resolved_storage()
        .expect("provider-backed build records the storage census");
    let slot = |domain: &str| {
        storage
            .slots
            .iter()
            .find(|slot| slot.durability.domain() == domain)
            .unwrap_or_else(|| panic!("{domain} slot missing: {:?}", storage.slots))
    };
    let schedule = slot("schedule");
    assert_eq!(
        schedule
            .durability
            .declaration()
            .expect("declared slot")
            .resolution,
        meerkat_core::DurabilityResolution::DeclaredEphemeral,
        "the provider's explicitly-ephemeral schedule declaration must flow verbatim"
    );
    assert!(schedule.backend.contains("stub-bundle"));
    assert!(
        slot("runtime").backend.contains("stub-bundle"),
        "runtime authority must ride the provider bundle, got: {:?}",
        storage.slots
    );
    assert!(
        slot("workgraph").backend.contains("stub-bundle"),
        "the workgraph must ride the provider bundle, got: {:?}",
        storage.slots
    );
    assert!(slot("continuity").backend.contains("stub-bundle"));

    runtime.shutdown().await;
}

/// A non-disk provider whose meerkat-level stores outlive one build, the way
/// a remote backend's do: every open hands out the same stores.
struct DurableStubRemoteMeerkatProvider {
    session_store: Arc<meerkat_store::MemoryStore>,
    runtime_store: Arc<meerkat_runtime::InMemoryRuntimeStore>,
    job_store: Arc<meerkat::MemoryDetachedJobStore>,
    schedule_store: Arc<meerkat_schedule::MemoryScheduleStore>,
    workgraph_store: Arc<meerkat::MemoryWorkGraphStore>,
    blob_store: Arc<meerkat_store::MemoryBlobStore>,
    artifact_store: Arc<meerkat_store::MemoryArtifactStore>,
}

impl DurableStubRemoteMeerkatProvider {
    fn new() -> Self {
        Self {
            session_store: Arc::new(meerkat_store::MemoryStore::new()),
            runtime_store: Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            job_store: Arc::new(meerkat::MemoryDetachedJobStore::new()),
            schedule_store: Arc::new(meerkat_schedule::MemoryScheduleStore::new()),
            workgraph_store: Arc::new(meerkat::MemoryWorkGraphStore::new()),
            blob_store: Arc::new(meerkat_store::MemoryBlobStore::new()),
            artifact_store: Arc::new(meerkat_store::MemoryArtifactStore::new()),
        }
    }
}

#[async_trait]
impl meerkat::storage_provider::RealmStorageProvider for DurableStubRemoteMeerkatProvider {
    fn name(&self) -> &'static str {
        "stub-durable-bundle"
    }

    async fn open(
        &self,
        ctx: &meerkat::storage_provider::RealmOpenContext,
    ) -> Result<meerkat::storage_provider::RealmStoreSet, meerkat::PersistenceError> {
        Ok(meerkat::storage_provider::RealmStoreSet {
            session_store: self.session_store.clone(),
            runtime_store: self.runtime_store.clone(),
            job_store: self.job_store.clone(),
            schedule_store: self.schedule_store.clone(),
            workgraph_store: self.workgraph_store.clone(),
            blob_store: self.blob_store.clone(),
            artifact_store: self.artifact_store.clone(),
            store_path: ctx.paths.root.clone(),
            projection_root: None,
            durability: [
                "sessions",
                "runtime",
                "jobs",
                "schedule",
                "workgraph",
                "blobs",
                "artifacts",
            ]
            .iter()
            .map(|domain| {
                meerkat_core::DurabilityDeclaration::durable(
                    domain,
                    meerkat_core::DurabilityResolution::DeclaredEphemeral,
                )
            })
            .collect(),
        })
    }
}

struct DurableStubBundleProvider {
    meerkat: DurableStubRemoteMeerkatProvider,
}

#[async_trait]
impl meerkat_meta::MetaStorageProvider for DurableStubBundleProvider {
    fn name(&self) -> &'static str {
        "stub-durable-bundle"
    }

    async fn open_realm(
        &self,
        ctx: &meerkat_meta::MetaRealmOpenContext,
    ) -> Result<meerkat_meta::MetaRealmStoreSet, meerkat_meta::MetaStorageProviderError> {
        let set = meerkat_meta::MetaRealmStoreSet {
            continuity_store: Arc::new(StubContinuityStore),
            lease_authority: meerkat_meta::MetaLeaseAuthority::FencingFloor(0),
            event_log_store: None,
            console_log_store: Arc::new(meerkat_meta::InMemoryConsoleLogStore::new()),
            metadata_store: Arc::new(meerkat_meta::InMemoryMetadataStore::new()),
            blob_store: Arc::new(meerkat_meta::blob_store::ObjectStoreBlobStore::memory()),
            agent_memory_provider: None,
            schedule_store: Arc::new(meerkat_schedule::MemoryScheduleStore::new()),
            durability: meerkat_meta::REQUIRED_META_DURABILITY_DOMAINS
                .iter()
                .map(|domain| {
                    meerkat_core::DurabilityDeclaration::durable(
                        domain,
                        meerkat_core::DurabilityResolution::DeclaredEphemeral,
                    )
                })
                .collect(),
        };
        meerkat_meta::enforce_fail_closed_store_set(&set, ctx)?;
        Ok(set)
    }

    fn meerkat_provider(&self) -> &dyn meerkat::storage_provider::RealmStorageProvider {
        &self.meerkat
    }
}

/// A persistent build over a non-disk provider keeps its runtime store in the
/// provider's backend, so no `runtime.sqlite` exists under the state
/// directory, while Core's member bindings stay in the local mob store. Its
/// second start must not read those bindings as identities whose runtime
/// store is gone: before the fix it was refused with `RuntimeStoreMissing`
/// once any member was bound.
#[tokio::test]
async fn a_non_disk_provider_build_restarts_with_a_bound_member() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let mob_id = unique_builder_mob_id();
    let provider = Arc::new(DurableStubBundleProvider {
        meerkat: DurableStubRemoteMeerkatProvider::new(),
    });
    for start in ["first", "second"] {
        let mut builder = UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .storage_provider(provider.clone())
            .persistent_state(&root)
            .ephemeral_blobs(true)
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alice",
            )])))
            .identity_runtime_instance_id("builder-provider-restart-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()));
        if start == "first" {
            builder =
                builder.meerkat_level_realm(meerkat_meta::MeerkatLevelRealmDeclaration::Fresh);
        }
        let runtime = Box::pin(builder.build())
            .await
            .unwrap_or_else(|error| panic!("{start} start over a non-disk provider: {error}"));
        // Sessions ride the provider's bundle, not a store under the state
        // directory.
        let storage = runtime
            .resolved_storage()
            .expect("provider-backed build records the storage census");
        assert!(
            storage.slots.iter().any(|slot| {
                slot.durability.domain() == "sessions"
                    && slot.detail.as_deref()
                        == Some("caller-injected store; durability rides with the injector")
            }),
            "{start} start: sessions must ride the provider's store, got: {:?}",
            storage.slots
        );
        runtime.shutdown().await;
        if start == "first" {
            // The precondition the old check misread: a bound member in the
            // local mob store, and no local runtime store.
            assert!(
                !root
                    .join(meerkat_meta::storage_layout::RUNTIME_DB_FILE_NAME)
                    .exists(),
                "the provider holds the runtime store"
            );
            let history = meerkat_mob::MobStorage::read_member_binding_history(
                root.join(meerkat_meta::storage_layout::EVENT_LOG_DB_FILE_NAME),
            )
            .await
            .expect("read the local mob store");
            assert!(
                history
                    .durable_identity_bindings()
                    .any(|binding| binding.session_id().is_some()),
                "the first start must bind the roster member to a session"
            );
        }
    }
}

/// One persistent build over `provider` on `root` whose roster binds
/// `agent:alice`, shut down again on success. `first` declares a fresh
/// meerkat-level realm, as a first start over a new backend must, and wakes
/// `agent:alice`: a seat builds nothing (Core's lazy residency), and the
/// first wake creates the member's session in the provider's runtime store.
async fn start_over_durable_stub(
    root: &std::path::Path,
    mob_id: &str,
    provider: Arc<DurableStubBundleProvider>,
    first: bool,
) -> Result<(), meerkat_meta::unified_runtime::UnifiedRuntimeBuilderError> {
    let mut builder = UnifiedRuntimeBuilder::default()
        .definition(test_definition_with_id(mob_id))
        .storage_provider(provider)
        .persistent_state(root)
        .ephemeral_blobs(true)
        .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
            "agent:alice",
        )])))
        .identity_runtime_instance_id("builder-provider-lost-runtime-test")
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()));
    if first {
        builder = builder.meerkat_level_realm(meerkat_meta::MeerkatLevelRealmDeclaration::Fresh);
    }
    let runtime = Box::pin(builder.build()).await?;
    if first {
        runtime
            .identity_runtime()
            .expect("identity runtime")
            .materialize(&AgentIdentity::parse("agent:alice").unwrap())
            .await
            .expect("the first wake creates alice's session");
    }
    runtime.shutdown().await;
    Ok(())
}

/// Whether `result` is the typed refusal of bindings whose provider-held
/// runtime store holds no session.
fn refused_for_lost_sessions(
    result: &Result<(), meerkat_meta::unified_runtime::UnifiedRuntimeBuilderError>,
) -> bool {
    matches!(
        result,
        Err(meerkat_meta::unified_runtime::UnifiedRuntimeBuilderError::StorageLayout(
            meerkat_meta::storage_layout::StorageLayoutError::RuntimeStoreLostSessions {
                bound_identities: 1,
                provider,
                ..
            }
        )) if provider == "stub-durable-bundle"
    )
}

/// A restart over a non-disk provider whose runtime store lost every session
/// (here: a new backend with empty stores, as an in-memory runtime store is
/// after a restart) while the local mob store still binds the roster member
/// to a session its first wake created is refused typed. Before the fix it
/// started, and the member came back Active on its lost session, where its
/// turns, resets and deletes fail with "session not found". (A seat its
/// first wake has not created loses nothing, and the check leaves it out.)
#[tokio::test]
async fn a_non_disk_provider_that_lost_every_session_refuses_the_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let mob_id = unique_builder_mob_id();
    let first = Arc::new(DurableStubBundleProvider {
        meerkat: DurableStubRemoteMeerkatProvider::new(),
    });
    start_over_durable_stub(&root, &mob_id, first, true)
        .await
        .expect("the first start binds the member");

    let lost = Arc::new(DurableStubBundleProvider {
        meerkat: DurableStubRemoteMeerkatProvider::new(),
    });
    let restarted = start_over_durable_stub(&root, &mob_id, lost, false).await;
    assert!(
        refused_for_lost_sessions(&restarted),
        "a restart whose provider runtime store lost every session must refuse \
         typed, got: {restarted:?}"
    );
}

/// The external path (continuity_store + lease_provider + scratch_dir, no
/// persistent_state, no storage provider, no mob spec) keeps its sessions in
/// an in-memory runtime store, so a restart would start every bound identity
/// with an empty transcript. The build refuses that unless
/// `ephemeral_runtime_store(true)` declares it; before the fix it started
/// silently.
#[tokio::test]
async fn the_external_path_refuses_an_undeclared_in_memory_runtime_store() {
    let tmp = tempfile::tempdir().unwrap();
    let external = || {
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&unique_builder_mob_id()))
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
            .scratch_dir(tmp.path())
            .identity_runtime_instance_id("builder-external-in-memory-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
    };
    Box::pin(assert_build_err_contains(
        external(),
        "declare ephemeral_runtime_store(true)",
    ))
    .await;
    let runtime = Box::pin(external().ephemeral_runtime_store(true).build())
        .await
        .expect("the declared in-memory runtime store builds");
    runtime.shutdown().await;
}

/// One provider-backed build over `root` (scratch or persistent), with an
/// optional realm declaration. Returns the realms the backend was opened
/// under, or the build error text.
async fn build_over_bundle(
    root: &std::path::Path,
    mob_id: &str,
    persistent: bool,
    declaration: Option<meerkat_meta::MeerkatLevelRealmDeclaration>,
) -> Result<Vec<String>, String> {
    let realms = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(StubBundleProvider {
        meerkat: StubRemoteMeerkatProvider {
            opened: Arc::new(AtomicBool::new(false)),
            realms: realms.clone(),
            whole_blob_sessions: None,
        },
    });
    let mut builder = UnifiedRuntimeBuilder::default()
        .definition(test_definition_with_id(mob_id))
        .storage_provider(provider)
        .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
        .identity_runtime_instance_id("builder-realm-declaration-test")
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()));
    builder = if persistent {
        // The stub bundle's stores are in memory; the persistent composition
        // requires that choice to be explicit.
        builder.persistent_state(root).ephemeral_blobs(true)
    } else {
        builder.scratch_dir(root)
    };
    if let Some(declaration) = declaration {
        builder = builder.meerkat_level_realm(declaration);
    }
    match Box::pin(builder.build()).await {
        Ok(runtime) => {
            runtime.shutdown().await;
            Ok(realms.lock().unwrap().clone())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// An adopted realm declared over unrecorded state is established (its
/// pin plus a recorded realm id) and then enforced: a later fresh
/// declaration refuses, and a later start without a declaration reopens
/// the adopted realm. Scratch and persistent roots behave alike.
#[tokio::test]
async fn an_adopted_realm_declaration_is_established_then_enforced_on_reopen() {
    use meerkat_meta::MeerkatLevelRealmDeclaration::{AdoptedPredecessor, Fresh};
    let predecessor = meerkat_meta::storage_predecessor::PREDECESSOR_REALM_ID;
    let fresh = meerkat_meta::storage_provider::DEFAULT_MEERKAT_LEVEL_REALM_ID;
    for persistent in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        // One installation keeps one mob across its restarts.
        let mob_id = unique_builder_mob_id();

        let first = build_over_bundle(&root, &mob_id, persistent, Some(AdoptedPredecessor))
            .await
            .unwrap_or_else(|error| {
                panic!("persistent={persistent}: adopted first start: {error}")
            });
        assert_eq!(
            first,
            vec![predecessor.to_string()],
            "persistent={persistent}"
        );
        assert!(root.join(predecessor).join("realm_manifest.json").exists());

        let conflicting = build_over_bundle(&root, &mob_id, persistent, Some(Fresh)).await;
        let error = conflicting.expect_err("a fresh declaration over an adopted realm refuses");
        assert!(
            error.contains("contradicts"),
            "persistent={persistent}: {error}"
        );
        assert!(!root.join(fresh).exists(), "persistent={persistent}");

        let reopened = build_over_bundle(&root, &mob_id, persistent, None)
            .await
            .unwrap_or_else(|error| panic!("persistent={persistent}: reopen: {error}"));
        assert_eq!(
            reopened,
            vec![predecessor.to_string()],
            "persistent={persistent}"
        );

        let redeclared = build_over_bundle(&root, &mob_id, persistent, Some(AdoptedPredecessor))
            .await
            .unwrap_or_else(|error| panic!("persistent={persistent}: redeclare: {error}"));
        assert_eq!(
            redeclared,
            vec![predecessor.to_string()],
            "persistent={persistent}"
        );
    }
}

/// Fresh-first: the default realm is pinned, and an adopted declaration
/// afterwards refuses.
#[tokio::test]
async fn a_fresh_realm_declaration_is_enforced_on_reopen() {
    use meerkat_meta::MeerkatLevelRealmDeclaration::{AdoptedPredecessor, Fresh};
    let fresh = meerkat_meta::storage_provider::DEFAULT_MEERKAT_LEVEL_REALM_ID;
    for persistent in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let mob_id = unique_builder_mob_id();
        let first = build_over_bundle(&root, &mob_id, persistent, Some(Fresh))
            .await
            .unwrap();
        assert_eq!(first, vec![fresh.to_string()]);
        let error = build_over_bundle(&root, &mob_id, persistent, Some(AdoptedPredecessor))
            .await
            .expect_err("an adopted declaration over a fresh pin refuses");
        assert!(error.contains("contradicts"), "{error}");
        let reopened = build_over_bundle(&root, &mob_id, persistent, None)
            .await
            .unwrap();
        assert_eq!(reopened, vec![fresh.to_string()]);
    }
}

async fn activation_regression_spec(
    root: &std::path::Path,
    mob_id: &str,
) -> meerkat_meta::MobBootstrapSpec {
    std::fs::create_dir_all(root).expect("activation fixture root");
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.default]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.default.tools]
comms = true
"#
    ))
    .expect("activation fixture definition");
    let (storage, provenance) =
        meerkat_meta::mob_composition_manifest::persistent_mob_storage(root.join("mob.sqlite3"))
            .expect("persistent mob ledger");
    // The persistent constructor installs the agent-tool identity slot even
    // for the classic composition, matching the gateway regression.
    meerkat_meta::MobBootstrapSpec::persistent(
        definition,
        storage,
        provenance,
        root.to_path_buf(),
        8,
    )
    .await
    .expect("persistent spec with agent mob tools")
    // Creates no agent child mob. Explicit ProcessBound keeps its in-process
    // restart and complete-cleanup oracle, so this fixture does NOT test the
    // default-persistent shutdown (child-root retention until process exit).
    .with_child_mob_storage(meerkat_meta::ChildMobStorage::ProcessBound)
    .with_options(meerkat_meta::MobBootstrapOptions {
        allow_ephemeral_sessions: false,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
    })
}

async fn activation_regression_builder(
    root: &std::path::Path,
    mob_id: &str,
) -> UnifiedRuntimeBuilder {
    UnifiedRuntimeBuilder::default()
        .mob_spec(activation_regression_spec(root, mob_id).await)
        .persistent_state(root)
        .module_config(meerkat_meta::MetaConfig {
            modules: Vec::new(),
            discovery: meerkat_meta::DiscoverySpec {
                namespace: mob_id.to_string(),
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        })
        .timeout(Duration::from_secs(2))
}

#[tokio::test]
async fn classic_persistent_builder_consumes_activation_before_returning_running() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();
    let member_id = meerkat_mob::AgentIdentity::from("activation-member");
    let first = Box::pin(
        activation_regression_builder(temp.path(), &mob_id)
            .await
            .build(),
    )
    .await
    .expect("first classic bootstrap");
    assert!(first.identity_runtime().is_none());
    assert_eq!(
        first
            .mob_handle()
            .status()
            .await
            .expect("first owner state"),
        meerkat_mob::MobState::Running
    );
    first
        .mob_handle()
        .spawn_spec(meerkat_mob::SpawnMemberSpec::new(
            meerkat_mob::ProfileName::from("default"),
            member_id.clone(),
        ))
        .await
        .expect("seed persistent member");
    let session_before = first
        .mob_handle()
        .resolve_bridge_session_id(&member_id)
        .await
        .expect("seed member has a bridge session");
    let turn = first
        .mob_handle()
        .member(&member_id)
        .await
        .expect("seed member handle")
        .start_turn(
            "seed a committed classic turn",
            meerkat_core::types::HandlingMode::Queue,
            Default::default(),
            None,
        )
        .await
        .expect("first turn admission");
    tokio::time::timeout(Duration::from_secs(10), turn.wait())
        .await
        .expect("first turn finishes")
        .expect("first turn commits");
    let shutdown = first.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{shutdown:?}");
    assert_eq!(
        first.mob_handle().status().await.expect("stopped owner"),
        meerkat_mob::MobState::Stopped
    );
    drop(first);

    let second = Box::pin(
        activation_regression_builder(temp.path(), &mob_id)
            .await
            .build(),
    )
    .await
    .expect("second classic bootstrap");
    assert!(second.identity_runtime().is_none());
    assert_eq!(
        second
            .mob_handle()
            .status()
            .await
            .expect("second owner state"),
        meerkat_mob::MobState::Running,
        "classic composition must consume its pending activation before build returns"
    );
    assert_eq!(
        second
            .mob_handle()
            .resolve_bridge_session_id(&member_id)
            .await,
        Some(session_before.clone()),
        "cold activation must retain the persisted member-session binding"
    );
    let turn = second
        .mob_handle()
        .member(&member_id)
        .await
        .expect("restored member handle")
        .start_turn(
            "commit another classic turn after cold activation",
            meerkat_core::types::HandlingMode::Queue,
            Default::default(),
            None,
        )
        .await
        .expect("restored member admits a turn");
    assert_eq!(turn.session_id(), Some(&session_before));
    tokio::time::timeout(Duration::from_secs(10), turn.wait())
        .await
        .expect("restored turn finishes")
        .expect("restored turn commits");
    let shutdown = second.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{shutdown:?}");
}

#[tokio::test]
async fn identity_persistent_builder_registers_owners_before_deferred_activation() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();
    let identity = AgentIdentity::parse("agent:activation").expect("identity");
    let roster = || {
        Arc::new(StubRosterProvider::new(vec![durable_spec(
            identity.as_str(),
        )]))
    };
    let first = Box::pin(
        activation_regression_builder(temp.path(), &mob_id)
            .await
            .roster_provider(roster())
            .build(),
    )
    .await
    .expect("first identity bootstrap");
    let identity_runtime = first.identity_runtime().expect("identity runtime");
    let bootstrap = identity_runtime.identity_bootstrap_status();
    assert!(
        bootstrap.ready,
        "first identity bootstrap must be ready before sending: {bootstrap:?}"
    );
    identity_runtime
        .send_awaiting_commit(
            &identity,
            &meerkat_core::ContentInput::Text("seed committed identity turn".to_string()),
        )
        .await
        .expect("first identity turn commits");
    let before = identity_runtime
        .status(&identity)
        .await
        .expect("seed identity");
    assert_eq!(before.state, IdentityLifecycleState::Active);
    assert!(before.session_id.is_some());
    let shutdown = first.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{shutdown:?}");
    assert_eq!(
        first.mob_handle().status().await.expect("stopped owner"),
        meerkat_mob::MobState::Stopped
    );
    // The exported identity view is a public owner (D67): release it with
    // the runtime before a successor opens the same state.
    drop(identity_runtime);
    drop(first);

    let second = Box::pin(
        activation_regression_builder(temp.path(), &mob_id)
            .await
            .roster_provider(roster())
            .build(),
    )
    .await
    .expect("second identity bootstrap");
    assert_eq!(
        second
            .mob_handle()
            .status()
            .await
            .expect("second owner state"),
        meerkat_mob::MobState::Running
    );
    let identity_runtime = second
        .identity_runtime()
        .expect("restored identity runtime");
    let bootstrap = identity_runtime.identity_bootstrap_status();
    assert!(
        bootstrap.ready,
        "restored identity bootstrap must be ready before sending: {bootstrap:?}"
    );
    let after = identity_runtime
        .status(&identity)
        .await
        .expect("restored identity");
    assert_eq!(after.state, IdentityLifecycleState::Active);
    assert_eq!(after.session_id, before.session_id);
    assert_eq!(after.agent_runtime_id, before.agent_runtime_id);
    assert_eq!(after.generation, before.generation);
    identity_runtime
        .send_awaiting_commit(
            &identity,
            &meerkat_core::ContentInput::Text(
                "commit identity turn after cold activation".to_string(),
            ),
        )
        .await
        .expect("restored identity turn commits with its registered authority");
    let shutdown = second.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{shutdown:?}");
}

/// Strict mode refuses, at build time and naming the provider, a storage
/// provider whose realm session store does not advertise incremental
/// persistence, instead of starting on the whole-blob fallback. Since 0.9.4
/// sessions live in Core's native session store, so a provider's realm
/// session store is the one strict mode can refuse; without the opt-in the
/// same provider builds (see
/// `builder_storage_provider_routes_meerkat_level_bundle_and_census`).
#[tokio::test]
async fn strict_incremental_persistence_refuses_a_whole_blob_provider_session_store() {
    let tmp = tempfile::tempdir().unwrap();
    let provider = Arc::new(StubBundleProvider {
        meerkat: StubRemoteMeerkatProvider {
            opened: Arc::new(AtomicBool::new(false)),
            realms: Arc::new(Mutex::new(Vec::new())),
            whole_blob_sessions: Some(tmp.path().join("sessions")),
        },
    });
    let result = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition())
            .storage_provider(provider)
            .meerkat_level_realm(meerkat_meta::MeerkatLevelRealmDeclaration::Fresh)
            .scratch_dir(tmp.path())
            .roster_provider(Arc::new(StubRosterProvider::new(vec![])))
            .identity_runtime_instance_id("builder-strict-incremental-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .require_incremental_session_persistence(true)
            .build(),
    )
    .await;
    match result {
        Err(
            meerkat_meta::unified_runtime::UnifiedRuntimeBuilderError::SessionStoreNotIncremental {
                store_kind,
            },
        ) => assert_eq!(
            store_kind, "stub-bundle session store",
            "the refusal names the provider's session store"
        ),
        Err(other) => panic!("expected SessionStoreNotIncremental, got {other}"),
        Ok(_) => panic!("strict mode must refuse a whole-blob provider session store"),
    }
}

// --- the continuity mirror ---------------------------------------------------

/// The self-hosted model the mirror harness's text identity runs on: a restore
/// boots it under the same name, so that identity's copy resumes without
/// provider keys. The harness itself runs on `TestClient` and never calls the
/// server.
const SLOT8_MODEL: &str = "slot8-fixture-model";

/// The catalog model the mirror harness's image identity runs on. Meta's image
/// gate refuses every self-hosted model, so the image-bearing session needs a
/// catalog model that takes images.
const SLOT8_IMAGE_MODEL: &str = "gpt-5.5";

fn slot8_definition_toml(mob_id: &str) -> String {
    format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.default]
model = "{SLOT8_MODEL}"
provider = "self_hosted"
runtime_mode = "turn_driven"

[profiles.default.tools]
comms = true

[profiles.vision]
model = "{SLOT8_IMAGE_MODEL}"
runtime_mode = "turn_driven"

[profiles.vision.tools]
comms = true
"#
    )
}

fn slot8_realm_binding(realm: &str) -> String {
    format!(
        r#"
[realm."{realm}"]
default_binding = "loop"

[realm."{realm}".backend.loop]
provider = "self_hosted"
backend_kind = "self_hosted"

[realm."{realm}".auth.loop]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}

[realm."{realm}".binding.loop]
backend_profile = "loop"
auth_profile = "loop"
default_model = "{SLOT8_MODEL}"
provider_default = true
"#
    )
}

fn slot8_host_config_toml(mob_id: &str) -> String {
    let mut config = format!(
        r#"
[self_hosted]
default_model = "{SLOT8_MODEL}"

[self_hosted.servers.loop]
base_url = "http://127.0.0.1:9"

[self_hosted.models."{SLOT8_MODEL}"]
server = "loop"
remote_model = "{SLOT8_MODEL}"
display_name = "Continuity mirror test model"
family = "{SLOT8_MODEL}"
"#
    );
    config.push_str(&slot8_realm_binding("global"));
    config.push_str(&slot8_realm_binding(&format!("mob.{mob_id}")));
    config
}

/// A 1x1 PNG, base64.
const MIRROR_TEST_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn mirror_lines(
    dir: &std::path::Path,
    name: &str,
) -> Vec<serde_json::Map<String, serde_json::Value>> {
    match std::fs::read_to_string(dir.join(name)) {
        Ok(text) => text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("{name}: {error}"),
    }
}

fn mirror_keys(row: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    let mut keys = row.keys().cloned().collect::<Vec<_>>();
    keys.sort();
    keys
}

/// The mirrored session for `session_id` in `dir`, decoded with the import's
/// own decoder.
fn mirrored_session(dir: &std::path::Path, session_id: &str) -> Option<meerkat_core::Session> {
    use base64::Engine as _;
    let row = mirror_lines(dir, "sessions.jsonl")
        .into_iter()
        .find(|row| row["session_id"] == session_id)?;
    let document = base64::engine::general_purpose::STANDARD
        .decode(row["data"].as_str().unwrap())
        .unwrap();
    Some(
        meerkat_core::Session::from_persisted_bytes(&document).expect("a current session document"),
    )
}

/// The session a sessions-file row holds, decoded with the import's own
/// decoder. For a row that keeps `row["data"]` as its reference: the session
/// it checks and the bytes it keeps then come from one read of the file.
fn mirror_row_session(row: &serde_json::Map<String, serde_json::Value>) -> meerkat_core::Session {
    use base64::Engine as _;
    let document = base64::engine::general_purpose::STANDARD
        .decode(row["data"].as_str().unwrap())
        .unwrap();
    meerkat_core::Session::from_persisted_bytes(&document).expect("a current session document")
}

/// The runtime-owned continuity mirror copies each identity's current record,
/// its committed session and the blobs that session references, in the rows
/// the continuity export's JSON Lines provider and restore_blobs.py read.
/// alice runs on the self-hosted model with two plain turns; bob runs on a
/// catalog model with an image turn, since Meta's image gate refuses every
/// self-hosted model. Shutdown writes the last copy without a stop() from the
/// host. With SLOT8_MIRROR_OUT set, the files and the source facts a restore
/// check needs are copied there.
#[tokio::test]
async fn the_continuity_mirror_copies_each_identity_current_session() {
    use meerkat_meta::unified_runtime::continuity_mirror::JsonlFileMirrorSink;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let mirror_dir = tmp.path().join("mirror");
    let mob_id = unique_builder_mob_id();
    let alice_spec = durable_spec("agent:alice");
    let bob_spec = durable_spec_with_profile("agent:bob", "vision");
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(
                meerkat_mob::MobDefinition::from_toml(&slot8_definition_toml(&mob_id))
                    .expect("mirror harness definition"),
            )
            .meerkat_config(
                toml::from_str::<meerkat::Config>(&slot8_host_config_toml(&mob_id))
                    .expect("mirror harness host config"),
            )
            .persistent_state(&root)
            .roster_provider(Arc::new(StubRosterProvider::new(vec![
                alice_spec.clone(),
                bob_spec.clone(),
            ])))
            .identity_runtime_instance_id("continuity-mirror-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .continuity_mirror(
                Arc::new(JsonlFileMirrorSink::new(&mirror_dir)),
                Duration::from_millis(100),
            )
            .build(),
    )
    .await
    .expect("build over persistent state with a mirror");
    let alice = AgentIdentity::parse("agent:alice").unwrap();
    let bob = AgentIdentity::parse("agent:bob").unwrap();
    let identity_runtime = runtime.identity_runtime().expect("identity runtime");
    for text in ["mirror me", "and a second turn"] {
        identity_runtime
            .send(&alice, &meerkat_core::ContentInput::Text(text.to_string()))
            .await
            .expect("alice's plain turn");
    }
    identity_runtime
        .send(
            &bob,
            &meerkat_core::ContentInput::Blocks(vec![
                meerkat_core::types::ContentBlock::Text {
                    text: "bob's image".to_string(),
                },
                meerkat_core::types::ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: meerkat_core::types::ImageData::Inline {
                        data: MIRROR_TEST_PNG.to_string(),
                    },
                },
            ]),
        )
        .await
        .expect("bob's image turn");

    let session_text = |identity: &str| {
        let records = mirror_lines(&mirror_dir, "records.jsonl");
        let record = records
            .iter()
            .find(|record| record["identity"] == identity)?;
        let session = mirrored_session(&mirror_dir, record["session_id"].as_str().unwrap())?;
        Some(serde_json::to_string(session.messages()).unwrap())
    };

    // The mirror follows committed state: wait until every turn and the
    // image's blob are in the copy.
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    while !session_text("agent:alice")
        .is_some_and(|text| text.contains("mirror me") && text.contains("and a second turn"))
        || !session_text("agent:bob").is_some_and(|text| text.contains("bob's image"))
        || mirror_lines(&mirror_dir, "blobs.jsonl").is_empty()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the mirror never showed every turn and the image: records {:?}, counts {:?}",
            mirror_lines(&mirror_dir, "records.jsonl"),
            runtime.continuity_mirror_counts().await,
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Shutdown stops the runtime-owned mirror itself, with a last round.
    tokio::time::timeout(Duration::from_mins(1), runtime.shutdown())
        .await
        .expect("shutdown with a mirror and no stop() from the host ends");

    let records = mirror_lines(&mirror_dir, "records.jsonl");
    assert_eq!(records.len(), 2, "{records:?}");
    for record in &records {
        assert_eq!(
            mirror_keys(record),
            [
                "agent_runtime_id",
                "checkpoint_version",
                "generation",
                "identity",
                "session_id"
            ],
            "exactly the JSON Lines provider's record keys"
        );
    }
    let session_of = |identity: &str| {
        let record = records
            .iter()
            .find(|record| record["identity"] == identity)
            .unwrap_or_else(|| panic!("no record for {identity}: {records:?}"));
        let session_id = record["session_id"].as_str().unwrap();
        let session = mirrored_session(&mirror_dir, session_id).unwrap();
        assert_eq!(session.id().to_string(), session_id);
        session
    };
    let alice_session = session_of("agent:alice");
    let bob_session = session_of("agent:bob");
    let sessions = mirror_lines(&mirror_dir, "sessions.jsonl");
    assert_eq!(sessions.len(), 2, "one row per session");
    for session in &sessions {
        assert_eq!(mirror_keys(session), ["data", "session_id"]);
    }
    let blobs = mirror_lines(&mirror_dir, "blobs.jsonl");
    assert_eq!(blobs.len(), 1, "{blobs:?}");
    assert_eq!(mirror_keys(&blobs[0]), ["blob_id", "data", "media_type"]);
    assert_eq!(blobs[0]["media_type"], "image/png");
    assert_eq!(blobs[0]["data"], MIRROR_TEST_PNG);
    let blob_id = blobs[0]["blob_id"].as_str().unwrap();
    assert!(
        serde_json::to_string(bob_session.messages())
            .unwrap()
            .contains(blob_id),
        "bob's session references the mirrored blob"
    );
    assert!(
        !serde_json::to_string(alice_session.messages())
            .unwrap()
            .contains(blob_id),
        "alice's session names no blob"
    );

    if let Some(out) = std::env::var_os("SLOT8_MIRROR_OUT") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        for name in ["records.jsonl", "sessions.jsonl", "blobs.jsonl"] {
            std::fs::copy(mirror_dir.join(name), out.join(name)).unwrap();
        }
        let write =
            |name: &str, contents: String| std::fs::write(out.join(name), contents).unwrap();
        write("mob-id.txt", format!("{mob_id}\n"));
        write("mob-config.toml", slot8_definition_toml(&mob_id));
        write("host-config.toml", slot8_host_config_toml(&mob_id));
        // alice: the self-hosted identity a restore resumes and runs a turn on.
        write("identity.txt", "agent:alice\n".to_string());
        write("profile.txt", "default\n".to_string());
        write("model.txt", format!("{SLOT8_MODEL}\n"));
        write(
            "roster-spec.json",
            serde_json::to_string_pretty(&alice_spec).unwrap(),
        );
        write(
            "source-messages.json",
            serde_json::to_string_pretty(alice_session.messages()).unwrap(),
        );
        // bob: the image-bearing identity whose blob a restore copies back.
        write("image-identity.txt", "agent:bob\n".to_string());
        write("image-profile.txt", "vision\n".to_string());
        write("image-model.txt", format!("{SLOT8_IMAGE_MODEL}\n"));
        write(
            "image-roster-spec.json",
            serde_json::to_string_pretty(&bob_spec).unwrap(),
        );
        write(
            "image-source-messages.json",
            serde_json::to_string_pretty(bob_session.messages()).unwrap(),
        );
    }
}

/// The JSON Lines sink keeps one row per session across puts: a changed
/// session replaces its row, and a session no record names is dropped.
#[tokio::test]
async fn the_continuity_mirror_file_sink_keeps_one_row_per_session() {
    use meerkat_meta::unified_runtime::continuity_mirror::{
        ContinuityMirrorRecord, ContinuityMirrorSession, ContinuityMirrorSink,
        ContinuityMirrorUpdate, JsonlFileMirrorSink,
    };
    let tmp = tempfile::tempdir().unwrap();
    let sink = JsonlFileMirrorSink::new(tmp.path());
    let record = |identity: &str, session: &str| ContinuityMirrorRecord {
        identity: identity.to_string(),
        agent_runtime_id: format!("rt:{identity}:1"),
        session_id: session.to_string(),
        generation: 1,
        checkpoint_version: 0,
    };
    let row = |session: &str, data: &str| ContinuityMirrorSession {
        session_id: session.to_string(),
        data: data.to_string(),
    };
    let a = "019f0000-0000-7000-8000-00000000000a";
    let b = "019f0000-0000-7000-8000-00000000000b";
    sink.put(&ContinuityMirrorUpdate {
        sequence: 1,
        records: vec![record("agent:a", a), record("agent:b", b)],
        changed_sessions: vec![row(a, "YQ=="), row(b, "Yg==")],
        session_ids: [a.to_string(), b.to_string()].into(),
    })
    .await
    .unwrap();
    // Only a changed: its row is replaced, never repeated.
    sink.put(&ContinuityMirrorUpdate {
        sequence: 2,
        records: vec![record("agent:a", a), record("agent:b", b)],
        changed_sessions: vec![row(a, "YTI=")],
        session_ids: [a.to_string(), b.to_string()].into(),
    })
    .await
    .unwrap();
    let sessions = mirror_lines(tmp.path(), "sessions.jsonl");
    assert_eq!(
        sessions
            .iter()
            .map(|row| (
                row["session_id"].as_str().unwrap(),
                row["data"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        [(a, "YTI="), (b, "Yg==")]
    );
    // b's identity is no longer mirrored: its record and session go.
    sink.put(&ContinuityMirrorUpdate {
        sequence: 3,
        records: vec![record("agent:a", a)],
        changed_sessions: Vec::new(),
        session_ids: [a.to_string()].into(),
    })
    .await
    .unwrap();
    assert_eq!(mirror_lines(tmp.path(), "records.jsonl").len(), 1);
    assert_eq!(mirror_lines(tmp.path(), "sessions.jsonl").len(), 1);
    assert!(
        std::fs::read_dir(tmp.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".partial")),
        "no partial file is left"
    );
}

/// A sink that never answers holds neither a round nor shutdown: the put
/// passes its deadline and counts as a failure, and the last round at
/// shutdown is cut at the stop deadline.
#[tokio::test]
async fn a_hung_continuity_mirror_sink_does_not_hold_shutdown() {
    use meerkat_meta::unified_runtime::continuity_mirror::{
        ContinuityMirrorBlob, ContinuityMirrorSink, ContinuityMirrorTimings, ContinuityMirrorUpdate,
    };
    struct HungSink;
    #[async_trait]
    impl ContinuityMirrorSink for HungSink {
        async fn put(&self, _update: &ContinuityMirrorUpdate) -> Result<(), String> {
            std::future::pending::<()>().await;
            Ok(())
        }
        async fn put_blob(&self, _blob: &ContinuityMirrorBlob) -> Result<(), String> {
            std::future::pending::<()>().await;
            Ok(())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let mob_id = unique_builder_mob_id();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(tmp.path().join("root"))
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alice",
            )])))
            .identity_runtime_instance_id("continuity-mirror-hung-sink-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .continuity_mirror_with_timings(
                Arc::new(HungSink),
                ContinuityMirrorTimings {
                    interval: Duration::from_millis(50),
                    put_deadline: Duration::from_millis(200),
                    stop_deadline: Duration::from_millis(500),
                },
            )
            .build(),
    )
    .await
    .expect("build");
    let counts = runtime
        .continuity_mirror_counts()
        .await
        .expect("the runtime holds its mirror");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while counts.failures.load(Ordering::Relaxed) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "no put ever timed out"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(counts.writes.load(Ordering::Relaxed), 0);
    tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
        .await
        .expect("a hung sink does not hold shutdown");
}

/// A first put slower than the put deadline is offered again: the copy still
/// reaches a complete snapshot once the sink keeps up. The member is woken
/// first: a seat builds nothing (Core's lazy residency), and the mirror
/// copies only sessions a wake created, so the snapshot holds alice's record
/// and session once her wake created it.
#[tokio::test]
async fn a_slow_first_continuity_mirror_put_is_offered_again() {
    use meerkat_meta::unified_runtime::continuity_mirror::{
        ContinuityMirrorBlob, ContinuityMirrorSink, ContinuityMirrorTimings,
        ContinuityMirrorUpdate, JsonlFileMirrorSink,
    };
    struct SlowFirstPut {
        inner: JsonlFileMirrorSink,
        calls: AtomicUsize,
    }
    #[async_trait]
    impl ContinuityMirrorSink for SlowFirstPut {
        async fn put(&self, update: &ContinuityMirrorUpdate) -> Result<(), String> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            self.inner.put(update).await
        }
        async fn put_blob(&self, blob: &ContinuityMirrorBlob) -> Result<(), String> {
            self.inner.put_blob(blob).await
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let mirror_dir = tmp.path().join("mirror");
    let mob_id = unique_builder_mob_id();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(tmp.path().join("root"))
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alice",
            )])))
            .identity_runtime_instance_id("continuity-mirror-slow-first-put-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .continuity_mirror_with_timings(
                Arc::new(SlowFirstPut {
                    inner: JsonlFileMirrorSink::new(&mirror_dir),
                    calls: AtomicUsize::new(0),
                }),
                ContinuityMirrorTimings {
                    interval: Duration::from_millis(50),
                    put_deadline: Duration::from_millis(300),
                    stop_deadline: Duration::from_secs(5),
                },
            )
            .build(),
    )
    .await
    .expect("build");
    runtime
        .identity_runtime()
        .expect("identity runtime")
        .materialize(&AgentIdentity::parse("agent:alice").unwrap())
        .await
        .expect("the wake creates alice's session");
    let counts = runtime.continuity_mirror_counts().await.expect("mirror");
    // A round before the wake may copy the empty roster; the copy is
    // complete once it holds alice's record and session. The sink writes the
    // files inside its put and the mirror counts a write only after the put
    // returns, so the wait also needs a counted write.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let records = loop {
        let records = mirror_lines(&mirror_dir, "records.jsonl");
        let complete = records.first().is_some_and(|record| {
            record["session_id"]
                .as_str()
                .is_some_and(|session_id| mirrored_session(&mirror_dir, session_id).is_some())
        });
        if complete && counts.writes.load(Ordering::Relaxed) >= 1 {
            break records;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the copy never completed: {records:?}, counts {counts:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(
        counts.failures.load(Ordering::Relaxed) >= 1,
        "the slow first put timed out"
    );
    assert!(counts.writes.load(Ordering::Relaxed) >= 1);
    assert_eq!(records.len(), 1, "{records:?}");
    tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
        .await
        .expect("shutdown");
}

/// The copy never follows a loss: when the runtime store loses an
/// identity's session while its binding stays, the mirror keeps the last
/// copied record and session, through more rounds and through shutdown.
#[tokio::test]
async fn the_continuity_mirror_keeps_its_copy_when_the_store_loses_a_session() {
    use meerkat_meta::unified_runtime::continuity_mirror::{
        ContinuityMirrorTimings, JsonlFileMirrorSink,
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let mirror_dir = tmp.path().join("mirror");
    let mob_id = unique_builder_mob_id();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(&root)
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alice",
            )])))
            .identity_runtime_instance_id("continuity-mirror-loss-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .continuity_mirror_with_timings(
                Arc::new(JsonlFileMirrorSink::new(&mirror_dir)),
                ContinuityMirrorTimings {
                    interval: Duration::from_millis(50),
                    put_deadline: Duration::from_secs(10),
                    stop_deadline: Duration::from_secs(10),
                },
            )
            .build(),
    )
    .await
    .expect("build");
    let identity = AgentIdentity::parse("agent:alice").unwrap();
    runtime
        .identity_runtime()
        .expect("identity runtime")
        .send(
            &identity,
            &meerkat_core::ContentInput::Text("keep me".to_string()),
        )
        .await
        .expect("turn");
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    let (session_id, copied) = loop {
        let records = mirror_lines(&mirror_dir, "records.jsonl");
        if let Some(record) = records.first() {
            let session_id = record["session_id"].as_str().unwrap().to_string();
            // One read of the sessions file gives both the row checked for
            // the turn and the reference kept. The mirror replaces the file
            // on every put, so a second read can already hold a later copy
            // than the first.
            let sessions = mirror_lines(&mirror_dir, "sessions.jsonl");
            if let Some(row) = sessions
                .iter()
                .find(|row| row["session_id"] == session_id.as_str())
                && serde_json::to_string(mirror_row_session(row).messages())
                    .unwrap()
                    .contains("keep me")
            {
                break (session_id, row["data"].clone());
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the turn was never copied"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    // The runtime store loses the session: every row that names it goes.
    {
        let connection = rusqlite::Connection::open(
            root.join(meerkat_meta::storage_layout::RUNTIME_DB_FILE_NAME),
        )
        .unwrap();
        connection.busy_timeout(Duration::from_secs(10)).unwrap();
        let tables: Vec<String> = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut deleted = 0;
        for table in tables {
            let has_session_id = connection
                .prepare(&format!(
                    "SELECT 1 FROM pragma_table_info('{table}') WHERE name = 'session_id'"
                ))
                .unwrap()
                .exists([])
                .unwrap();
            if has_session_id {
                deleted += connection
                    .execute(
                        &format!("DELETE FROM \"{table}\" WHERE session_id = ?1"),
                        [&session_id],
                    )
                    .unwrap();
            }
        }
        assert!(deleted > 0, "the store held the session");
    }

    let counts = runtime.continuity_mirror_counts().await.expect("mirror");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while counts.kept_after_loss.load(Ordering::Relaxed) + counts.failures.load(Ordering::Relaxed)
        == 0
    {
        assert!(
            std::time::Instant::now() < deadline,
            "no round saw the loss"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // More rounds, then shutdown with its last round: the copy holds.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _ = tokio::time::timeout(Duration::from_mins(1), runtime.shutdown()).await;
    let records = mirror_lines(&mirror_dir, "records.jsonl");
    assert_eq!(records.len(), 1, "the record stays: {records:?}");
    assert_eq!(records[0]["session_id"], session_id.as_str());
    let sessions = mirror_lines(&mirror_dir, "sessions.jsonl");
    let row = sessions
        .iter()
        .find(|row| row["session_id"] == session_id.as_str())
        .expect("the session stays in the copy");
    assert_eq!(
        row["data"], copied,
        "the last copied document is kept as it was"
    );
}

/// A dormant identity stays in the copy: retire releases the member's
/// materialization and keeps it seated on the same session (its next
/// delivery wakes it there), and the mirror goes on copying that session
/// rather than holding it as a loss. A fresh mirror on the next start, with
/// no rows of its own, copies the dormant identity's session too: it can
/// only do so by reading it.
#[tokio::test]
async fn the_continuity_mirror_keeps_copying_a_dormant_identity() {
    use meerkat_meta::unified_runtime::continuity_mirror::{
        ContinuityMirrorTimings, JsonlFileMirrorSink,
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let mob_id = unique_builder_mob_id();
    let start = |mirror_dir: std::path::PathBuf| {
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(&root)
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alice",
            )])))
            .identity_runtime_instance_id("continuity-mirror-dormant-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .continuity_mirror_with_timings(
                Arc::new(JsonlFileMirrorSink::new(mirror_dir)),
                ContinuityMirrorTimings {
                    interval: Duration::from_millis(50),
                    put_deadline: Duration::from_secs(10),
                    stop_deadline: Duration::from_secs(10),
                },
            )
            .build()
    };
    // The session id the copy in `dir` names for alice, once that session
    // holds `text`.
    let copied = |dir: &std::path::Path, text: &str| {
        let records = mirror_lines(dir, "records.jsonl");
        records.first().and_then(|record| {
            let session_id = record["session_id"].as_str()?.to_string();
            mirrored_session(dir, &session_id)
                .filter(|session| {
                    serde_json::to_string(session.messages())
                        .unwrap()
                        .contains(text)
                })
                .map(|_| session_id)
        })
    };

    let mirror_dir = tmp.path().join("mirror");
    let runtime = Box::pin(start(mirror_dir.clone())).await.expect("build");
    let identity = AgentIdentity::parse("agent:alice").unwrap();
    let identity_runtime = runtime.identity_runtime().expect("identity runtime");
    identity_runtime
        .send(
            &identity,
            &meerkat_core::ContentInput::Text("before the retire".to_string()),
        )
        .await
        .expect("turn");
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    let session_id = loop {
        if let Some(session_id) = copied(&mirror_dir, "before the retire") {
            break session_id;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the turn was never copied"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    identity_runtime.retire(&identity).await.expect("retire");
    let counts = runtime.continuity_mirror_counts().await.expect("mirror");
    // Rounds after the retire: the dormant identity is copied, not lost.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        counts.kept_after_loss.load(Ordering::Relaxed),
        0,
        "a dormant identity's session is still read, not lost"
    );
    assert_eq!(counts.failures.load(Ordering::Relaxed), 0);
    assert_eq!(
        copied(&mirror_dir, "before the retire").as_deref(),
        Some(session_id.as_str())
    );
    tokio::time::timeout(Duration::from_mins(1), runtime.shutdown())
        .await
        .expect("shutdown");
    assert_eq!(
        copied(&mirror_dir, "before the retire").as_deref(),
        Some(session_id.as_str())
    );
    // The restart takes the state directory's ownership locks, which the
    // first runtime holds until it is dropped.
    drop(identity_runtime);
    drop(runtime);

    // The next start, with a new mirror directory: the first round has no
    // last rows to keep, so the dormant session is in the copy only if the
    // round read it.
    let mirror_dir = tmp.path().join("mirror-after-restart");
    let runtime = Box::pin(start(mirror_dir.clone()))
        .await
        .expect("restart over the dormant identity");
    let counts = runtime.continuity_mirror_counts().await.expect("mirror");
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    while copied(&mirror_dir, "before the retire").as_deref() != Some(session_id.as_str()) {
        assert!(
            std::time::Instant::now() < deadline,
            "a fresh mirror never copied the dormant session: records {:?}, not mirrored {}, \
             failures {}",
            mirror_lines(&mirror_dir, "records.jsonl"),
            counts.not_mirrored.load(Ordering::Relaxed),
            counts.failures.load(Ordering::Relaxed),
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(counts.not_mirrored.load(Ordering::Relaxed), 0);
    assert_eq!(counts.failures.load(Ordering::Relaxed), 0);
    tokio::time::timeout(Duration::from_mins(1), runtime.shutdown())
        .await
        .expect("shutdown after the restart");
}

/// An identity whose member Core retired stays in the copy: Core's retire
/// archives the member's session, which then reads `Revivable`, and the
/// mirror goes on copying it rather than holding it as a loss. (Meta's own
/// retire only releases the member and archives nothing, so this row retires
/// through Core's mob, the way a host retires a member it made itself.)
#[tokio::test]
async fn the_continuity_mirror_keeps_copying_a_session_core_archived() {
    use meerkat_meta::unified_runtime::continuity_mirror::{
        ContinuityMirrorTimings, JsonlFileMirrorSink,
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let mob_id = unique_builder_mob_id();
    let mirror_dir = tmp.path().join("mirror");
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(&root)
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alice",
            )])))
            .identity_runtime_instance_id("continuity-mirror-archived-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .continuity_mirror_with_timings(
                Arc::new(JsonlFileMirrorSink::new(&mirror_dir)),
                ContinuityMirrorTimings {
                    interval: Duration::from_millis(50),
                    put_deadline: Duration::from_secs(10),
                    stop_deadline: Duration::from_secs(10),
                },
            )
            .build(),
    )
    .await
    .expect("build");
    // The session id the copy names for alice, once that session holds
    // `text`.
    let copied = |text: &str| {
        let records = mirror_lines(&mirror_dir, "records.jsonl");
        records.first().and_then(|record| {
            let session_id = record["session_id"].as_str()?.to_string();
            mirrored_session(&mirror_dir, &session_id)
                .filter(|session| {
                    serde_json::to_string(session.messages())
                        .unwrap()
                        .contains(text)
                })
                .map(|_| session_id)
        })
    };
    let identity = AgentIdentity::parse("agent:alice").unwrap();
    let identity_runtime = runtime.identity_runtime().expect("identity runtime");
    identity_runtime
        .send(
            &identity,
            &meerkat_core::ContentInput::Text("before Core's retire".to_string()),
        )
        .await
        .expect("turn");
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    let session_id = loop {
        if let Some(session_id) = copied("before Core's retire") {
            break session_id;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the turn was never copied"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    runtime
        .mob_handle()
        .retire(meerkat_meta::member_comms_id::roster_member_id_for_identity(identity.as_str()))
        .await
        .expect("Core retires alice's member, archiving its session");
    let counts = runtime.continuity_mirror_counts().await.expect("mirror");
    // Rounds after the retire: the archived session is read, not lost.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        counts.kept_after_loss.load(Ordering::Relaxed),
        0,
        "an archived session reads Revivable and is copied, not held as a loss"
    );
    assert_eq!(counts.not_mirrored.load(Ordering::Relaxed), 0);
    assert_eq!(counts.failures.load(Ordering::Relaxed), 0);
    assert_eq!(
        copied("before Core's retire").as_deref(),
        Some(session_id.as_str())
    );
    tokio::time::timeout(Duration::from_mins(1), runtime.shutdown())
        .await
        .expect("shutdown");
    assert_eq!(
        copied("before Core's retire").as_deref(),
        Some(session_id.as_str()),
        "the last round kept the archived session in the copy"
    );
}

/// A mirror on a runtime that is not identity-first would copy nothing, so
/// the build refuses it rather than run a silent no-op.
#[tokio::test]
async fn the_continuity_mirror_is_refused_on_a_runtime_that_is_not_identity_first() {
    use meerkat_meta::unified_runtime::continuity_mirror::JsonlFileMirrorSink;
    let tmp = tempfile::tempdir().unwrap();
    let result = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&unique_builder_mob_id()))
            .persistent_state(tmp.path().join("root"))
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .continuity_mirror(
                Arc::new(JsonlFileMirrorSink::new(tmp.path().join("mirror"))),
                Duration::from_secs(1),
            )
            .build(),
    )
    .await;
    let error = match result {
        Ok(runtime) => {
            runtime.shutdown().await;
            panic!("a runtime that is not identity-first must refuse the mirror");
        }
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains("continuity_mirror()") && error.contains("not identity-first"),
        "{error}"
    );
}

/// A blob the sink does not take holds back only the session that references
/// it: the other identity's rows still go out, and the held session follows,
/// with its blob, once the sink takes it.
#[tokio::test]
async fn a_continuity_mirror_blob_the_sink_refuses_holds_back_only_its_session() {
    use meerkat_meta::unified_runtime::continuity_mirror::{
        ContinuityMirrorBlob, ContinuityMirrorSink, ContinuityMirrorUpdate, JsonlFileMirrorSink,
    };

    struct RefusesBlobs {
        inner: JsonlFileMirrorSink,
        refusing: AtomicBool,
        refused: AtomicUsize,
    }
    #[async_trait]
    impl ContinuityMirrorSink for RefusesBlobs {
        async fn put(&self, update: &ContinuityMirrorUpdate) -> Result<(), String> {
            self.inner.put(update).await
        }
        async fn put_blob(&self, blob: &ContinuityMirrorBlob) -> Result<(), String> {
            if self.refusing.load(Ordering::SeqCst) {
                self.refused.fetch_add(1, Ordering::SeqCst);
                return Err("blobs are refused for now".to_string());
            }
            self.inner.put_blob(blob).await
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let mirror_dir = tmp.path().join("mirror");
    let mob_id = unique_builder_mob_id();
    let sink = Arc::new(RefusesBlobs {
        inner: JsonlFileMirrorSink::new(&mirror_dir),
        refusing: AtomicBool::new(true),
        refused: AtomicUsize::new(0),
    });
    // A catalog model that takes images: Meta's image gate refuses every
    // self-hosted model, so the restore harness's profile cannot carry one.
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(
                meerkat_mob::MobDefinition::from_toml(&test_definition_toml(&mob_id))
                    .expect("blob hold definition"),
            )
            .persistent_state(&root)
            .roster_provider(Arc::new(StubRosterProvider::new(vec![
                durable_spec("agent:alice"),
                durable_spec("agent:bob"),
            ])))
            .identity_runtime_instance_id("continuity-mirror-blob-hold-test")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .continuity_mirror(sink.clone(), Duration::from_millis(100))
            .build(),
    )
    .await
    .expect("build over persistent state with a mirror");
    let identity_runtime = runtime.identity_runtime().expect("identity runtime");
    let alice = AgentIdentity::parse("agent:alice").unwrap();
    let bob = AgentIdentity::parse("agent:bob").unwrap();
    identity_runtime
        .send(
            &alice,
            &meerkat_core::ContentInput::Blocks(vec![
                meerkat_core::types::ContentBlock::Text {
                    text: "alice's image".to_string(),
                },
                meerkat_core::types::ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: meerkat_core::types::ImageData::Inline {
                        data: MIRROR_TEST_PNG.to_string(),
                    },
                },
            ]),
        )
        .await
        .expect("image turn");
    identity_runtime
        .send(
            &bob,
            &meerkat_core::ContentInput::Text("bob's plain turn".to_string()),
        )
        .await
        .expect("plain turn");

    let session_text = |identity: &str| {
        let records = mirror_lines(&mirror_dir, "records.jsonl");
        let record = records
            .iter()
            .find(|record| record["identity"] == identity)?;
        let session = mirrored_session(&mirror_dir, record["session_id"].as_str().unwrap())?;
        Some(serde_json::to_string(session.messages()).unwrap())
    };

    // While the sink refuses blobs, alice's image turn is held and bob's turn
    // goes out: alice keeps her last rows, if she has any.
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    while sink.refused.load(Ordering::SeqCst) == 0
        || !session_text("agent:bob").is_some_and(|text| text.contains("bob's plain turn"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "alice's blob was never refused or bob never went out: refused {}, records {:?}",
            sink.refused.load(Ordering::SeqCst),
            mirror_lines(&mirror_dir, "records.jsonl"),
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        session_text("agent:alice").is_none_or(|text| !text.contains("alice's image")),
        "alice's image turn went out without its blob"
    );
    assert!(mirror_lines(&mirror_dir, "blobs.jsonl").is_empty());

    // Once the sink takes blobs, alice's image turn follows with its blob.
    sink.refusing.store(false, Ordering::SeqCst);
    let deadline = std::time::Instant::now() + Duration::from_mins(1);
    while !session_text("agent:alice").is_some_and(|text| text.contains("alice's image")) {
        assert!(
            std::time::Instant::now() < deadline,
            "alice never went out once the sink took blobs: records {:?}",
            mirror_lines(&mirror_dir, "records.jsonl"),
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let blobs = mirror_lines(&mirror_dir, "blobs.jsonl");
    assert_eq!(blobs.len(), 1, "{blobs:?}");
    assert_eq!(blobs[0]["data"], MIRROR_TEST_PNG);
    assert!(
        session_text("agent:alice")
            .unwrap()
            .contains(blobs[0]["blob_id"].as_str().unwrap()),
        "alice's session references the mirrored blob"
    );
    assert!(
        session_text("agent:bob").is_some_and(|text| text.contains("bob's plain turn")),
        "bob keeps his rows"
    );
    tokio::time::timeout(Duration::from_mins(1), runtime.shutdown())
        .await
        .expect("shutdown ends");
}

#[derive(Default)]
struct DirtyRestartClient {
    inner: meerkat_client::TestClient,
    requests: Mutex<Vec<LlmRequest>>,
}

impl LlmClient for DirtyRestartClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        self.inner.project_replay_messages(messages)
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        self.requests.lock().unwrap().push(request.clone());
        self.inner.stream(request)
    }

    fn provider(&self) -> meerkat_core::Provider {
        self.inner.provider()
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// A process exit leaves the mob ledger Running. Unlike a stopped mob's
/// deferred activation, this restores members inside prepare(), before the
/// identity runtime is built. Core's native stores hold the identity's
/// session binding and its committed turn, so the restore keeps both with no
/// owner registration before prepare.
#[tokio::test]
async fn identity_persistent_builder_registers_owners_before_dirty_prepare() {
    const CHILD_STATE: &str = "META_BUILDER_DIRTY_OWNER_STATE";
    const TEST_NAME: &str = "identity_persistent_builder_registers_owners_before_dirty_prepare";
    const MOB_ID: &str = "builder-dirty-owner-regression";
    const SEED: &str = "committed-before-dirty-exit-f6f9d3";

    let child_state = std::env::var_os(CHILD_STATE);
    let temp = child_state.is_none().then(|| tempfile::tempdir().unwrap());
    let state = child_state
        .as_ref()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| temp.as_ref().unwrap().path().to_path_buf());
    if child_state.is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_STATE, &state)
            .env("MEERKAT_DISABLE_GRAPH_DECODE_MEMO", "1")
            .env("RUST_MIN_STACK", "33554432")
            .output()
            .expect("run first boot in an isolated process");
        assert!(
            output.status.success(),
            "first boot failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let identity = AgentIdentity::parse("agent:dirty-owner").unwrap();
    let client = Arc::new(DirtyRestartClient::default());
    let roster = Arc::new(StubRosterProvider::new(vec![durable_spec(
        identity.as_str(),
    )]));
    let (mob_storage, mob_provenance) =
        meerkat_meta::mob_composition_manifest::persistent_mob_storage(state.join("mob.sqlite3"))
            .expect("open persistent mob journal");
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(MOB_ID))
            .mob_storage(mob_storage, mob_provenance)
            .persistent_state(&state)
            .continuity_from_state_dir(&state)
            .await
            .expect("open authoritative continuity")
            .roster_provider(roster.clone())
            .default_llm_client(client.clone())
            .build(),
    )
    .await
    .expect("bootstrap continuity-backed runtime");
    let identities = runtime.identity_runtime().unwrap();
    assert!(identities.identity_bootstrap_status().ready);
    let status = identities.status(&identity).await.unwrap();
    assert_eq!(status.state, IdentityLifecycleState::Active);
    let session_id = status.session_id.unwrap().to_string();
    assert!(
        client.requests.lock().unwrap().is_empty(),
        "restoration alone must not invoke the model"
    );

    if child_state.is_some() {
        identities
            .send_awaiting_commit(
                &identity,
                &meerkat_core::ContentInput::Text(SEED.to_string()),
            )
            .await
            .expect("seed turn commits");
        std::fs::write(state.join("expected-session-id"), session_id).unwrap();
        assert_eq!(
            runtime.mob_handle().status().await.unwrap(),
            meerkat_mob::MobState::Running
        );
        // Intentionally bypass every destructor and shutdown: this is the
        // production failure mode, not a graceful stop followed by restart.
        std::process::exit(0);
    }

    assert_eq!(
        session_id,
        std::fs::read_to_string(state.join("expected-session-id")).unwrap(),
        "dirty recovery must preserve the native session binding"
    );
    identities
        .send_awaiting_commit(
            &identity,
            &meerkat_core::ContentInput::Text("continue after dirty recovery".to_string()),
        )
        .await
        .expect("restored session admits and commits another real turn");
    assert!(
        client.requests.lock().unwrap().iter().any(|request| {
            serde_json::to_string(&request.messages)
                .unwrap()
                .contains(SEED)
        }),
        "the restored model context must contain the committed pre-exit turn"
    );
    let shutdown = runtime.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{shutdown:?}");
}

/// One `[profiles.<name>]` per name, the shape the stored-definition rows
/// resume.
fn roster_definition(mob_id: &str, profiles: &[&str]) -> meerkat_mob::MobDefinition {
    let mut toml = format!("[mob]\nid = \"{mob_id}\"\n");
    for profile in profiles {
        toml.push_str(&format!(
            r#"
[profiles.{profile}]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.{profile}.tools]
comms = true
"#
        ));
    }
    meerkat_mob::MobDefinition::from_toml(&toml).expect("roster fixture definition")
}

/// Resolves one identity per profile of the definition it is handed
/// (`agent:<profile>`) and records each call's profile names, so a row can
/// tell which definition a roster was resolved from.
#[derive(Default)]
struct DefinitionRosterProvider {
    calls: Mutex<Vec<Option<Vec<String>>>>,
}

impl DefinitionRosterProvider {
    fn calls(&self) -> Vec<Option<Vec<String>>> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl RosterProvider for DefinitionRosterProvider {
    async fn roster(&self, context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        let profiles = context.mob_definition.as_ref().map(|definition| {
            definition
                .profiles
                .keys()
                .map(|profile| profile.as_str().to_string())
                .collect::<Vec<_>>()
        });
        self.calls.lock().unwrap().push(profiles.clone());
        Ok(profiles
            .unwrap_or_default()
            .iter()
            .map(|profile| durable_spec_with_profile(&format!("agent:{profile}"), profile))
            .collect())
    }
}

/// A [`DefinitionRosterProvider`] that first writes `seed` into the mob's
/// event log: host code landing a write between the builder's read of the
/// mob storage and the mob's preparation.
struct SeedingRosterProvider {
    roster: DefinitionRosterProvider,
    events: Arc<meerkat_mob::InMemoryMobEventStore>,
    seed: Mutex<Option<meerkat_mob::MobDefinition>>,
}

#[async_trait]
impl RosterProvider for SeedingRosterProvider {
    async fn roster(&self, context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        let seed = self.seed.lock().unwrap().take();
        if let Some(definition) = seed {
            seed_mob_created(&self.events, definition).await;
        }
        self.roster.roster(context).await
    }
}

/// Writes the `MobCreated` event a create would, so the log holds `definition`.
async fn seed_mob_created(
    events: &meerkat_mob::InMemoryMobEventStore,
    definition: meerkat_mob::MobDefinition,
) {
    meerkat_mob::MobEventStore::append(
        events,
        meerkat_mob::NewMobEvent::for_test(
            definition.id.clone(),
            meerkat_mob::MobEventKind::MobCreated {
                definition: Box::new(definition),
            },
        ),
    )
    .await
    .expect("seed the mob event log");
}

/// The persistent composition of [`activation_regression_spec`] over a
/// chosen definition, on a durable mob ledger beside the sessions.
async fn roster_definition_spec(
    root: &std::path::Path,
    definition: meerkat_mob::MobDefinition,
) -> meerkat_meta::MobBootstrapSpec {
    let (storage, provenance) =
        meerkat_meta::mob_composition_manifest::persistent_mob_storage(root.join("mob.sqlite3"))
            .expect("persistent mob ledger");
    roster_definition_spec_over(root, definition, storage, provenance).await
}

/// [`roster_definition_spec`] over a chosen mob storage and provenance; the
/// sessions stay durable under `root`.
async fn roster_definition_spec_over(
    root: &std::path::Path,
    definition: meerkat_mob::MobDefinition,
    storage: meerkat_mob::MobStorage,
    provenance: meerkat_meta::mob_composition_manifest::MobStorageProvenance,
) -> meerkat_meta::MobBootstrapSpec {
    std::fs::create_dir_all(root).expect("roster fixture root");
    meerkat_meta::MobBootstrapSpec::persistent(
        definition,
        storage,
        provenance,
        root.to_path_buf(),
        8,
    )
    .await
    .expect("persistent spec with agent mob tools")
    .with_child_mob_storage(meerkat_meta::ChildMobStorage::ProcessBound)
    .with_options(meerkat_meta::MobBootstrapOptions {
        allow_ephemeral_sessions: false,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
    })
}

async fn build_roster_definition_runtime(
    root: &std::path::Path,
    mob_id: &str,
    spec: meerkat_meta::MobBootstrapSpec,
    roster: Arc<dyn RosterProvider>,
) -> Result<meerkat_meta::UnifiedRuntime, meerkat_meta::UnifiedRuntimeBuilderError> {
    Box::pin(
        UnifiedRuntimeBuilder::default()
            .mob_spec(spec)
            .persistent_state(root)
            .module_config(meerkat_meta::MetaConfig {
                modules: Vec::new(),
                discovery: meerkat_meta::DiscoverySpec {
                    namespace: mob_id.to_string(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            })
            .timeout(Duration::from_secs(2))
            .roster_provider(roster)
            .build(),
    )
    .await
}

/// Stops a runtime and releases it, so a successor can open the same state.
/// Callers drop their exported identity views (public owners, D67) first.
async fn stop_roster_definition_runtime(runtime: meerkat_meta::UnifiedRuntime) {
    let shutdown = runtime.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{shutdown:?}");
    drop(runtime);
}

fn lead_only() -> Option<Vec<String>> {
    Some(vec!["lead".to_string()])
}

/// A candidate launch that knowingly boots the STORED mob definition
/// (`CandidateDefinition::Stored`) while its supplied definition adds a
/// profile resolves its roster from the stored definition: the roster
/// provider is handed the definition the stored mob runs, so no identity is
/// resolved for the supplied profile the stored mob does not have.
///
/// The stored mob reads stopped (the authoritative launch before it shut
/// down), and a candidate lifts no stopped mob: the mob stays stopped, and
/// the identity the stored definition names is known to the candidate and
/// left to the authoritative launch, unweighed (`mob_stopped`), which lifts
/// the mob and applies the roster. The identity reads active there because
/// Core holds its stored member: a candidate moves no member's standing.
#[tokio::test]
async fn a_candidate_resume_resolves_its_roster_from_the_stored_definition() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();
    let lead = AgentIdentity::parse("agent:lead").expect("lead identity");
    let worker = AgentIdentity::parse("agent:worker").expect("worker identity");

    let first = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead"])).await,
        Arc::new(DefinitionRosterProvider::default()),
    )
    .await
    .expect("authoritative first boot");
    assert!(
        first
            .identity_runtime()
            .expect("first identity runtime")
            .identity_bootstrap_status()
            .ready
    );
    stop_roster_definition_runtime(first).await;

    let roster = Arc::new(DefinitionRosterProvider::default());
    let candidate = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead", "worker"]))
            .await
            .with_composition_authority(
                meerkat_meta::mob_composition_manifest::CompositionAuthority::NonAuthoritative,
            )
            .with_candidate_definition(
                meerkat_meta::mob_composition_manifest::CandidateDefinition::Stored,
            ),
        roster.clone(),
    )
    .await;
    // Judged before the build result: a roster resolved from the supplied
    // definition names an identity whose profile the stored mob lacks.
    let calls = roster.calls();
    assert_eq!(
        calls.first(),
        Some(&lead_only()),
        "the roster resolved before mob preparation must come from the stored definition \
         the candidate boots, not the supplied one: {calls:?}"
    );
    let candidate = candidate.expect("the candidate boots the stored definition");
    assert_eq!(
        candidate
            .mob_handle()
            .status()
            .await
            .expect("candidate mob state"),
        meerkat_mob::MobState::Stopped,
        "a candidate lifts no stopped launch mob"
    );
    let identities = candidate.identity_runtime().expect("identity runtime");
    let bootstrap = identities.identity_bootstrap_status();
    assert!(bootstrap.ready, "{bootstrap:?}");
    assert_eq!(
        bootstrap
            .deferred
            .iter()
            .map(|deferred| (deferred.identity.clone(), deferred.reason.as_str()))
            .collect::<Vec<_>>(),
        [(lead.clone(), "mob_stopped")],
        "the stored definition's identity, and no other, is left to the authoritative launch, \
         unweighed: {bootstrap:?}"
    );
    assert_eq!(
        bootstrap.counts.broken, 0,
        "a candidate reads no identity broken from an apply it never made: {bootstrap:?}"
    );
    let status = identities
        .status(&lead)
        .await
        .expect("the candidate knows the stored definition's identity");
    assert_eq!(
        status.state,
        IdentityLifecycleState::Active,
        "the identity reads as Core holds its stored member, whose standing a candidate does \
         not move: {status:?}"
    );
    assert!(
        matches!(
            identities.status(&worker).await,
            Err(meerkat_meta::identity_first::IdentityRuntimeError::UnknownIdentity(_))
        ),
        "no identity is resolved for the supplied profile the stored mob lacks"
    );
    let calls = roster.calls();
    assert!(
        calls.iter().all(|call| call == &lead_only()),
        "every roster call of the candidate boot sees the stored definition: {calls:?}"
    );
    drop(identities);
    stop_roster_definition_runtime(candidate).await;
}

/// Existing behaviour: a fresh boot resolves its roster from the supplied
/// definition (nothing is stored yet), and an authoritative resume of the
/// unchanged definition resolves the same roster and resumes the same
/// identity session.
#[tokio::test]
async fn an_unchanged_resume_and_a_fresh_boot_resolve_the_supplied_roster() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();
    let lead = AgentIdentity::parse("agent:lead").expect("lead identity");

    let fresh_roster = Arc::new(DefinitionRosterProvider::default());
    let fresh = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead"])).await,
        fresh_roster.clone(),
    )
    .await
    .expect("fresh boot");
    let calls = fresh_roster.calls();
    assert_eq!(calls.first(), Some(&lead_only()), "{calls:?}");
    let identities = fresh.identity_runtime().expect("fresh identity runtime");
    assert!(identities.identity_bootstrap_status().ready);
    let before = identities.status(&lead).await.expect("fresh lead");
    assert_eq!(before.state, IdentityLifecycleState::Active);
    assert!(before.session_id.is_some());
    drop(identities);
    stop_roster_definition_runtime(fresh).await;

    let resume_roster = Arc::new(DefinitionRosterProvider::default());
    let resumed = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead"])).await,
        resume_roster.clone(),
    )
    .await
    .expect("unchanged authoritative resume");
    let calls = resume_roster.calls();
    assert_eq!(calls.first(), Some(&lead_only()), "{calls:?}");
    let identities = resumed
        .identity_runtime()
        .expect("resumed identity runtime");
    assert!(identities.identity_bootstrap_status().ready);
    let after = identities.status(&lead).await.expect("resumed lead");
    assert_eq!(after.state, IdentityLifecycleState::Active);
    assert_eq!(after.session_id, before.session_id);
    drop(identities);
    stop_roster_definition_runtime(resumed).await;
}

/// An authoritative resume whose supplied definition differs from the stored
/// one is refused by the composition pin before its roster is resolved: the
/// roster provider never sees a stored definition that has not passed the
/// composition checks.
#[tokio::test]
async fn an_authoritative_resume_of_a_changed_definition_is_refused_before_the_roster() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();

    let first = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead"])).await,
        Arc::new(DefinitionRosterProvider::default()),
    )
    .await
    .expect("authoritative first boot");
    stop_roster_definition_runtime(first).await;

    let roster = Arc::new(DefinitionRosterProvider::default());
    let refused = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead", "worker"])).await,
        roster.clone(),
    )
    .await;
    let calls = roster.calls();
    assert!(
        calls.is_empty(),
        "the roster provider must not see a definition that failed the composition checks: \
         {calls:?}"
    );
    let Err(error) = refused else {
        panic!("an authoritative resume of a changed definition must be refused");
    };
    assert!(
        error
            .to_string()
            .contains("diverges from the canonical definition"),
        "{error}"
    );
}

/// A candidate launch whose supplied definition differs from the stored one,
/// without acknowledging the stored definition (the default,
/// `CandidateDefinition::RequireMatch`), is refused before its roster is
/// resolved.
#[tokio::test]
async fn a_candidate_resume_of_a_changed_definition_is_refused_before_the_roster() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();

    let first = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead"])).await,
        Arc::new(DefinitionRosterProvider::default()),
    )
    .await
    .expect("authoritative first boot");
    stop_roster_definition_runtime(first).await;

    let roster = Arc::new(DefinitionRosterProvider::default());
    let refused = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead", "worker"]))
            .await
            .with_composition_authority(
                meerkat_meta::mob_composition_manifest::CompositionAuthority::NonAuthoritative,
            ),
        roster.clone(),
    )
    .await;
    let calls = roster.calls();
    assert!(
        calls.is_empty(),
        "the roster provider must not see a definition that failed the composition checks: \
         {calls:?}"
    );
    let Err(error) = refused else {
        panic!("a candidate resume of a changed definition must be refused");
    };
    assert!(
        matches!(
            &error,
            meerkat_meta::UnifiedRuntimeBuilderError::Bootstrap(
                meerkat_meta::UnifiedRuntimeBootstrapError::Mob(
                    meerkat_meta::MobRuntimeError::CompositionProvenance(
                        meerkat_meta::mob_composition_manifest::MobCompositionProvenanceError::CandidateDivergent {
                            fields
                        }
                    )
                )
            ) if fields.iter().any(|field| field.starts_with("profiles.worker"))
        ),
        "{error}"
    );
}

/// An authoritative resume of a storage whose composition manifest is gone
/// adopts the supplied definition as its recorded composition, as before:
/// the judgement made before the roster is resolved defers that write to
/// the mob's preparation, which records the manifest.
#[tokio::test]
async fn a_resume_without_its_manifest_records_the_supplied_composition() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();
    let manifest =
        meerkat_meta::mob_composition_manifest::manifest_path(&temp.path().join("mob.sqlite3"));

    let first = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead"])).await,
        Arc::new(DefinitionRosterProvider::default()),
    )
    .await
    .expect("authoritative first boot");
    stop_roster_definition_runtime(first).await;
    assert!(manifest.exists(), "the first boot records its composition");
    std::fs::remove_file(&manifest).expect("remove the composition manifest");

    let roster = Arc::new(DefinitionRosterProvider::default());
    let resumed = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec(temp.path(), roster_definition(&mob_id, &["lead"])).await,
        roster.clone(),
    )
    .await
    .expect("a resume without a manifest adopts the supplied composition");
    let calls = roster.calls();
    assert_eq!(calls.first(), Some(&lead_only()), "{calls:?}");
    assert!(
        manifest.exists(),
        "the resume records the supplied definition as the composition"
    );
    stop_roster_definition_runtime(resumed).await;
}

/// The in-process arm: a mob storage declared in-process (a shared
/// in-memory event log here, with the sessions on disk) resumes without
/// composition verification, so it boots the stored definition whatever was
/// supplied. An unchanged resume still boots, bound to the snapshot its
/// roster was resolved from, and a resume whose supplied definition adds a
/// profile resolves its roster from the stored definition it runs.
#[tokio::test]
async fn an_in_process_resume_resolves_its_roster_from_the_stored_definition() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();
    let lead = AgentIdentity::parse("agent:lead").expect("lead identity");
    let worker = AgentIdentity::parse("agent:worker").expect("worker identity");
    let storage = meerkat_mob::MobStorage::in_memory();
    let in_process =
        meerkat_meta::mob_composition_manifest::MobStorageProvenance::declared_ephemeral;

    let first = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec_over(
            temp.path(),
            roster_definition(&mob_id, &["lead"]),
            storage.clone(),
            in_process(),
        )
        .await,
        Arc::new(DefinitionRosterProvider::default()),
    )
    .await
    .expect("in-process first boot");
    let identities = first.identity_runtime().expect("first identity runtime");
    let before = identities.status(&lead).await.expect("first lead");
    assert_eq!(before.state, IdentityLifecycleState::Active);
    drop(identities);
    stop_roster_definition_runtime(first).await;

    let roster = Arc::new(DefinitionRosterProvider::default());
    let unchanged = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec_over(
            temp.path(),
            roster_definition(&mob_id, &["lead"]),
            storage.clone(),
            in_process(),
        )
        .await,
        roster.clone(),
    )
    .await
    .expect("an unchanged in-process resume boots");
    let calls = roster.calls();
    assert_eq!(calls.first(), Some(&lead_only()), "{calls:?}");
    let identities = unchanged
        .identity_runtime()
        .expect("resumed identity runtime");
    let after = identities.status(&lead).await.expect("resumed lead");
    assert_eq!(after.state, IdentityLifecycleState::Active);
    assert_eq!(after.session_id, before.session_id);
    drop(identities);
    stop_roster_definition_runtime(unchanged).await;

    let roster = Arc::new(DefinitionRosterProvider::default());
    let changed = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec_over(
            temp.path(),
            roster_definition(&mob_id, &["lead", "worker"]),
            storage.clone(),
            in_process(),
        )
        .await,
        roster.clone(),
    )
    .await;
    let calls = roster.calls();
    assert_eq!(
        calls.first(),
        Some(&lead_only()),
        "the in-process resume runs the stored definition, so its roster must be resolved \
         from it, not from the supplied one: {calls:?}"
    );
    let changed = changed.expect("the in-process resume boots the stored definition");
    let identities = changed.identity_runtime().expect("identity runtime");
    assert_eq!(
        identities.status(&lead).await.expect("lead").state,
        IdentityLifecycleState::Active
    );
    assert!(
        matches!(
            identities.status(&worker).await,
            Err(meerkat_meta::identity_first::IdentityRuntimeError::UnknownIdentity(_))
        ),
        "no identity is resolved for the supplied profile the running mob lacks"
    );
    drop(identities);
    stop_roster_definition_runtime(changed).await;
}

/// A definition written into the mob's event log after the builder read it
/// empty (by the roster provider itself, which runs between that read and
/// the mob's preparation) is refused, not resumed: the roster was resolved
/// from the supplied definition, not from the one that appeared.
#[tokio::test]
async fn a_definition_written_after_the_roster_was_resolved_is_refused() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();
    let events = Arc::new(meerkat_mob::InMemoryMobEventStore::new());
    let roster = Arc::new(SeedingRosterProvider {
        roster: DefinitionRosterProvider::default(),
        events: events.clone(),
        seed: Mutex::new(Some(roster_definition(&mob_id, &["lead", "worker"]))),
    });

    let result = build_roster_definition_runtime(
        temp.path(),
        &mob_id,
        roster_definition_spec_over(
            temp.path(),
            roster_definition(&mob_id, &["lead"]),
            meerkat_mob::MobStorage::with_events(events.clone()),
            meerkat_meta::mob_composition_manifest::MobStorageProvenance::declared_ephemeral(),
        )
        .await,
        roster.clone(),
    )
    .await;
    let calls = roster.roster.calls();
    assert_eq!(
        calls.first(),
        Some(&lead_only()),
        "the roster was resolved from the supplied definition: {calls:?}"
    );
    let Err(error) = result else {
        panic!("a definition that appeared after the roster was resolved must not be resumed");
    };
    // Core's typed refusal (expected epoch 0: the storage held no definition
    // when the roster was resolved), named by its cause.
    assert!(
        matches!(
            &error,
            meerkat_meta::UnifiedRuntimeBuilderError::Bootstrap(
                meerkat_meta::UnifiedRuntimeBootstrapError::IdentityFirst(detail)
            ) if detail.contains(
                "the mob storage gained a definition after this boot resolved its roster"
            ) && detail.contains("mob definition authority changed before resume: expected epoch 0")
        ),
        "{error}"
    );
}

/// A storage that already holds events, with nothing declared about what it
/// is, is refused before its stored definition reaches the roster provider:
/// the `UnprovenStorage` refusal mob preparation makes, now ahead of the host
/// code the builder's read of the storage feeds.
#[tokio::test]
async fn an_undeclared_storage_holding_events_is_refused_before_the_roster_is_resolved() {
    let temp = tempfile::tempdir().expect("temp directory");
    let mob_id = unique_builder_mob_id();
    let events = Arc::new(meerkat_mob::InMemoryMobEventStore::new());
    seed_mob_created(&events, roster_definition(&mob_id, &["lead"])).await;
    let roster = Arc::new(DefinitionRosterProvider::default());

    // A persistent spec refuses undeclared mob storage when composed, so
    // this row composes the identity-first external path, which takes it.
    let result = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(roster_definition(&mob_id, &["lead"]))
            .mob_storage(
                meerkat_mob::MobStorage::with_events(events.clone()),
                meerkat_meta::mob_composition_manifest::MobStorageProvenance::default(),
            )
            .continuity_store(Arc::new(StubContinuityStore))
            .lease_provider(Arc::new(StubLeaseProvider))
            .roster_provider(roster.clone())
            .scratch_dir(temp.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("undeclared-storage")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await;
    let calls = roster.calls();
    assert!(
        calls.is_empty(),
        "the roster provider must not see an undeclared storage's definition: {calls:?}"
    );
    let Err(error) = result else {
        panic!("an undeclared storage holding events must be refused");
    };
    assert!(
        matches!(
            &error,
            meerkat_meta::UnifiedRuntimeBuilderError::Bootstrap(
                meerkat_meta::UnifiedRuntimeBootstrapError::Mob(
                    meerkat_meta::MobRuntimeError::CompositionProvenance(
                        meerkat_meta::mob_composition_manifest::MobCompositionProvenanceError::UnprovenStorage
                    )
                )
            )
        ),
        "{error}"
    );
}

/// R40 and R41, with the boot set basis row: a host that sends no mode
/// reports `eager_materialize`; every roster identity is listed `active`
/// and none is deferred; no member is materialized, at the first boot or
/// after a restart; and the start's member plan read which members hold
/// work from the composition's own runtime store (`Observed`), never the
/// fallback that materializes every member.
#[tokio::test]
async fn a_persistent_boot_seats_every_identity_unmaterialized_over_an_observed_boot_set() {
    let state = tempfile::tempdir().unwrap();
    let mob_id = unique_builder_mob_id();
    let roster = vec![
        durable_spec("agent:alpha"),
        durable_spec("agent:beta"),
        durable_spec("agent:gamma"),
    ];

    for boot in ["first boot", "restart"] {
        let runtime = Box::pin(
            UnifiedRuntimeBuilder::default()
                .definition(test_definition_with_id(&mob_id))
                .persistent_state(state.path())
                .roster_provider(Arc::new(StubRosterProvider::new(roster.clone())))
                .identity_runtime_instance_id("builder-seated-boot-rows")
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("the persistent identity-first build starts");
        let identity_runtime = runtime.identity_runtime().expect("identity runtime");
        let status = identity_runtime.identity_bootstrap_status();
        assert_eq!(
            status.mode,
            IdentityBootstrapMode::EagerMaterialize,
            "{boot}: the reported default mode"
        );
        assert!(status.complete && status.ready, "{boot}: {status:?}");
        assert!(status.deferred.is_empty(), "{boot}: {status:?}");
        assert_eq!(status.identities.len(), roster.len(), "{boot}");
        assert!(
            status
                .identities
                .values()
                .all(|entry| entry.state == IdentityBootstrapState::Active),
            "{boot}: every seated identity reads active: {status:?}"
        );

        let handle = runtime.mob_handle();
        assert_eq!(
            handle.boot_set_basis(),
            meerkat_mob::MobBootSetBasis::Observed,
            "{boot}: the runtime store answered the boot obligation scan"
        );
        for spec in &roster {
            let member = meerkat_meta::member_comms_id::mob_member_id(spec.identity.as_str());
            assert_eq!(
                handle.member_materialization_for_test(&member),
                Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Dormant),
                "{boot}: {} holds no work, so it is not materialized",
                spec.identity
            );
        }
        runtime.shutdown().await;
    }
}

/// A seated identity's peer info is the endpoint Core's MobMachine recorded
/// at its seat, and the read wakes nothing. The default boot materializes
/// no member, so no comms runtime of the member is live and its roster row
/// projects no comms identity: the peer-info read
/// (`UnifiedRuntime::local_member_peer_info`, which `meta/cross_mob/peer_info`
/// answers from when an SDK builds a cross-mob peer spec) refused every
/// seated identity `NoCommsInfo` until its first delivery.
#[tokio::test]
async fn a_seated_identitys_peer_info_is_its_recorded_endpoint_and_wakes_nothing() {
    let state = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&unique_builder_mob_id()))
            .persistent_state(state.path())
            .session_identity_config_root(keys.path())
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alpha",
            )])))
            .identity_runtime_instance_id("builder-seated-peer-info")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("the persistent identity-first build starts");
    let handle = runtime.mob_handle();
    let member = meerkat_meta::member_comms_id::mob_member_id("agent:alpha");
    let dormant = Some(meerkat_mob::machines::mob_machine::MemberMaterializationPhase::Dormant);
    assert_eq!(
        handle.member_materialization_for_test(&member),
        dormant,
        "the default boot seats the identity unmaterialized"
    );
    let recorded = handle
        .member_peer_endpoint(&member)
        .await
        .expect("read the member's endpoint")
        .expect("the seat recorded the member's endpoint");

    let (peer_id, comms_name, address) = runtime
        .local_member_peer_info("agent:alpha")
        .await
        .expect("a seated identity's peer info is its recorded endpoint");

    assert_eq!(peer_id, recorded.descriptor.peer_id.to_string());
    assert!(
        comms_name.ends_with(member.as_str()),
        "the peer info names the identity's roster member: {comms_name}"
    );
    assert_eq!(address, format!("inproc://{comms_name}"));
    assert_eq!(
        handle.member_materialization_for_test(&member),
        dormant,
        "the peer-info read woke nothing"
    );
    runtime.shutdown().await;
}

/// A host adopts a seated identity through
/// `mob/adopt_member_identity_declaration` before any delivery has woken it.
/// The default boot seats the identity with its session unborn (the member's
/// first wake creates it), and Meerkat's adoption reads that session first,
/// so the route wakes the member, as a delivery would, before it hands the
/// adoption to Meerkat. Without the wake the route answered `SessionError`
/// `NotFound` for every identity a boot seated.
#[tokio::test]
async fn a_host_adopts_a_seated_identity_before_its_first_delivery() {
    let state = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let mob_id = unique_builder_mob_id();
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(&mob_id))
            .persistent_state(state.path())
            .session_identity_config_root(keys.path())
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                "agent:alpha",
            )])))
            .identity_runtime_instance_id("builder-seated-adoption")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("the persistent identity-first build starts");
    let handle = runtime.mob_handle();
    let member = meerkat_meta::member_comms_id::mob_member_id("agent:alpha");
    assert!(
        handle.member_unmaterialized(&member),
        "the default boot seats the identity unmaterialized"
    );
    // Adoption states the member's exact baseline: its role, runtime mode
    // and roster labels, on the session its seat binds.
    let entry = handle
        .get_member(&member)
        .await
        .expect("Core's roster read")
        .expect("the seated member");
    let session_id = handle
        .resolve_bridge_session_id(&member)
        .await
        .expect("the seat binds the member to a session");
    let request = json!({
        "jsonrpc": "2.0",
        "id": "adopt",
        "method": "mob/adopt_member_identity_declaration",
        "params": {
            "mob_id": mob_id,
            "agent_identity": "agent:alpha",
            "request_id": "seated-adoption-1",
            "precondition": "expected_absent",
            "declaration_scope": "seated-adoption-host",
            "declaration_revision": 1,
            "session": {
                "session_id": session_id,
                "lineage_id": format!("session:{session_id}"),
                "lineage_generation": 0,
                "authority_policy": "require_existing"
            },
            "member": {
                "profile_name": "default",
                "runtime_mode": "turn_driven",
                "labels": entry.labels,
                "execution": { "execution": "controlling_session" }
            },
            "owned_wiring": [],
            "convergence": { "kind": "drain", "max_wait_ms": 5000 }
        }
    });

    let reply: serde_json::Value = serde_json::from_str(
        &handle_unified_rpc_json(
            &runtime,
            &request.to_string(),
            Duration::from_secs(30),
            None,
            None,
        )
        .await,
    )
    .expect("a JSON-RPC reply");

    assert_eq!(
        reply["error"],
        serde_json::Value::Null,
        "a seated identity is adopted before its first delivery: {reply}"
    );
    assert_eq!(
        reply["result"]["adoption"]["desired_revision"],
        json!(1),
        "{reply}"
    );
    runtime.shutdown().await;
}

// Raw host composition: the caller owns the service/factory, whose agent
// factory keeps the members' comms identities under its own root
// (`identity-home`). The mob seats members under the root the composed
// service reports; a root the spec declares overrides it.
fn raw_identity_root_spec(
    state: &std::path::Path,
    mob_id: &str,
) -> (
    meerkat_meta::MobBootstrapSpec,
    Arc<meerkat_runtime::MeerkatMachine>,
    Arc<dyn meerkat_runtime::RuntimeStore>,
) {
    std::fs::create_dir_all(state).expect("raw spec state directory");
    let (sessions, store) = meerkat_meta::mob_handle_runtime::open_native_session_pair(
        state,
        &meerkat_meta::storage_provider::default_meerkat_level_realm(),
    )
    .expect("raw spec native session pair");
    let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
    let machine = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(store.clone(), blobs.clone())
            .expect("raw spec machine"),
    );
    let factory = meerkat::AgentFactory::new(state)
        .session_store(sessions.clone())
        .user_config_root(state.join("identity-home"))
        .builtins(false)
        .comms(true);
    let mut builder = meerkat::FactoryAgentBuilder::new(factory, meerkat::Config::default());
    builder.default_blob_store = Some(blobs.clone());
    let service: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(
        meerkat::PersistentSessionService::new(builder, 8, sessions, store.clone(), blobs)
            .with_canonical_runtime_adapter(machine.clone()),
    );
    let (storage, provenance) =
        meerkat_meta::mob_composition_manifest::persistent_mob_storage(state.join("mob.sqlite3"))
            .expect("raw spec mob storage");
    let spec =
        meerkat_meta::MobBootstrapSpec::new(test_definition_with_id(mob_id), storage, service)
            .with_mob_storage_provenance(provenance)
            .with_durable_runtime_store(&store)
            .with_runtime_archived_terminal_authority(store.clone())
            .with_session_runtime_adapter(machine.clone())
            .expect("raw spec shared machine")
            .with_child_mob_storage(meerkat_meta::ChildMobStorage::ProcessBound)
            .with_options(meerkat_meta::MobBootstrapOptions {
                allow_ephemeral_sessions: false,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
            });
    (spec, machine, store)
}

/// What a raw spec declares about the members' comms identity root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawIdentityRoot {
    /// Nothing: the mob seats under the root the composed session service
    /// reports for its agent factory, the factory's own.
    Derived,
    /// The factory's own root, with `with_session_identity_config_root`.
    Declared,
    /// Another root than the factory's, with
    /// `with_session_identity_config_root`: the declaration wins anyway.
    DeclaredElsewhere,
}

impl RawIdentityRoot {
    /// The user-global root whose `.rkat/session_comms_identity` the seats
    /// mint the members' key pairs under.
    fn seat_home(self, state: &std::path::Path) -> std::path::PathBuf {
        match self {
            Self::Derived | Self::Declared => state.join("identity-home"),
            Self::DeclaredElsewhere => state.join("elsewhere-home"),
        }
    }
}

/// The key directory of `session` under the user-global root `home`.
fn raw_session_keys(
    home: &std::path::Path,
    session: &meerkat_core::SessionId,
) -> std::path::PathBuf {
    home.join(".rkat/session_comms_identity")
        .join(session.to_string())
}

/// One real boot and wake, with every exported owner dropped before returning.
/// Catch assertion unwinds so a failing regression still joins shutdown.
async fn observe_raw_identity_root(
    state: &std::path::Path,
    mob_id: &str,
    root: RawIdentityRoot,
) -> (meerkat_core::SessionId, Vec<u8>) {
    use futures::FutureExt;
    use meerkat_mob::machines::mob_machine::MemberMaterializationPhase;

    let (spec, machine, store) = raw_identity_root_spec(state, mob_id);
    let spec = match root {
        RawIdentityRoot::Derived => spec,
        RawIdentityRoot::Declared | RawIdentityRoot::DeclaredElsewhere => {
            spec.with_session_identity_config_root(root.seat_home(state))
        }
    };
    let identity = AgentIdentity::parse("raw-root:member").expect("fixture identity");
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .mob_spec(spec)
            .persistent_state(state)
            .identity_bootstrap_mode(IdentityBootstrapMode::LazyMaterialize)
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                identity.as_str(),
            )])))
            .module_config(meerkat_meta::MetaConfig {
                modules: Vec::new(),
                discovery: meerkat_meta::DiscoverySpec {
                    namespace: mob_id.to_owned(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            })
            .timeout(Duration::from_secs(20))
            .build(),
    )
    .await
    .expect("raw spec lazy bootstrap");
    let observation = std::panic::AssertUnwindSafe(async {
        let identities = runtime.identity_runtime().expect("actual identity runtime");
        let handle = runtime.mob_handle();
        let member = meerkat_meta::member_comms_id::mob_member_id(identity.as_str());
        let seated = identities
            .status(&identity)
            .await
            .expect("actual seated member");
        let session = seated.session_id.expect("seat owns a durable session");
        let logical = meerkat_runtime::LogicalRuntimeId::for_session(&session);
        assert_eq!(
            handle.member_materialization_for_test(&member),
            Some(MemberMaterializationPhase::Dormant),
        );
        assert!(
            machine
                .current_executor_attachment_witness(&session)
                .await
                .is_none()
        );
        assert!(
            store
                .load_input_states_strict(&logical)
                .await
                .unwrap()
                .is_empty()
        );
        // The seat read (or minted) the member's key pair under the root it
        // took: the declared one when the spec declares one, else the one
        // the session service reports.
        assert!(
            raw_session_keys(&root.seat_home(state), &session)
                .join("identity.key")
                .is_file(),
            "{root:?}: the seat keeps the member's key pair under its root"
        );
        if root == RawIdentityRoot::DeclaredElsewhere {
            assert!(
                !raw_session_keys(&state.join("identity-home"), &session).exists(),
                "the declared root won: nothing was seated under the reported one"
            );
        }

        let materialized = identities.materialize_tracked(&identity).await;
        if root == RawIdentityRoot::DeclaredElsewhere {
            // The member's first build keeps its key pair where its factory
            // keeps them, not under the declared root: Core's exact endpoint
            // mismatch, through Meta's typed final wake refusal.
            assert!(matches!(
                materialized,
                Err(meerkat_meta::identity_first::IdentityRuntimeError::AdmissionFailed {
                    identity: refused_identity,
                    detail,
                }) if refused_identity == identity
                    && detail.contains("cannot publish its comms endpoint")
                    && detail.contains("disagrees with its durable generation endpoint")
            ));
        } else {
            let scope = materialized
                .expect("the factory's root must preserve the seated endpoint")
                .expect("native member owns a delivery scope");
            assert_eq!(scope.session_id(), &session);
            assert_eq!(
                handle.member_materialization_for_test(&member),
                Some(MemberMaterializationPhase::Live),
            );
            assert!(
                machine
                    .current_executor_attachment_witness(&session)
                    .await
                    .is_some()
            );
        }
        assert!(
            store
                .load_input_states_strict(&logical)
                .await
                .unwrap()
                .is_empty()
        );
        let public_key = if root == RawIdentityRoot::DeclaredElsewhere {
            Vec::new()
        } else {
            let key = std::fs::read(
                raw_session_keys(&state.join("identity-home"), &session).join("identity.pub"),
            )
            .expect("factory persisted the session public key");
            assert_eq!(key.len(), 32);
            key
        };
        (session, public_key)
    })
    .catch_unwind()
    .await;
    let shutdown = runtime.shutdown().await;
    drop(runtime);
    drop(machine);
    drop(store);
    assert!(
        shutdown.cleanup_completed(),
        "raw spec shutdown: {shutdown:?}"
    );
    match observation {
        Ok(observation) => observation,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[tokio::test]
async fn raw_spec_declared_identity_root_materializes_dormant_member() {
    let state = tempfile::tempdir().unwrap();
    observe_raw_identity_root(
        state.path(),
        &unique_builder_mob_id(),
        RawIdentityRoot::Declared,
    )
    .await;
}

/// A host composing its own session service, whose agent factory keeps the
/// members' comms identities under a root of its own, needs no declaration:
/// the mob seats members under the root the service reports, and a dormant
/// member materializes with the endpoint its seat recorded. RED before the
/// report existed: the mob seated under the platform's default root, and
/// the member's first wake was refused typed ("disagrees with its durable
/// generation endpoint").
#[tokio::test]
async fn raw_spec_derived_identity_root_materializes_dormant_member() {
    let state = tempfile::tempdir().unwrap();
    observe_raw_identity_root(
        state.path(),
        &unique_builder_mob_id(),
        RawIdentityRoot::Derived,
    )
    .await;
}

/// `with_session_identity_config_root` still overrides the root the session
/// service reports: the seat mints the member's key pair under the declared
/// root even where the factory keeps it elsewhere, and the member's first
/// wake is then refused typed, never re-keyed silently.
#[tokio::test]
async fn raw_spec_declared_identity_root_wins_over_the_derived_one() {
    let state = tempfile::tempdir().unwrap();
    observe_raw_identity_root(
        state.path(),
        &unique_builder_mob_id(),
        RawIdentityRoot::DeclaredElsewhere,
    )
    .await;
}

#[tokio::test]
async fn raw_spec_identity_root_survives_cold_reopen() {
    for root in [RawIdentityRoot::Declared, RawIdentityRoot::Derived] {
        let state = tempfile::tempdir().unwrap();
        let mob_id = unique_builder_mob_id();
        let (original_session, original_key) =
            observe_raw_identity_root(state.path(), &mob_id, root).await;
        // The first observation joined shutdown and dropped every runtime,
        // identity, service, machine and store owner. Reopen all of them from
        // disk.
        let (reopened_session, reopened_key) =
            observe_raw_identity_root(state.path(), &mob_id, root).await;
        assert_eq!(reopened_session, original_session, "{root:?}");
        assert!(
            reopened_key == original_key,
            "{root:?}: the durable endpoint key must not rotate"
        );
    }
}

#[tokio::test]
async fn raw_spec_empty_identity_root_is_refused_before_bootstrap() {
    const REASON: &str = "session_identity_config_root() must not be empty: an empty root would resolve the members' comms identity directory against the working directory";
    for empty in ["", "  "] {
        let state = tempfile::tempdir().unwrap();
        let (spec, machine, store) = raw_identity_root_spec(state.path(), &unique_builder_mob_id());
        let result =
            meerkat_meta::MobRuntime::bootstrap(spec.with_session_identity_config_root(empty))
                .await;
        let error = match result {
            Err(error) => error,
            Ok(runtime) => {
                runtime
                    .handle()
                    .shutdown()
                    .await
                    .expect("unexpected runtime cleanup");
                panic!("empty root must be refused before bootstrap");
            }
        };
        drop(machine);
        drop(store);
        assert!(
            matches!(error, meerkat_meta::MobRuntimeError::InvalidConfig(reason) if reason == REASON)
        );
        assert!(
            !state
                .path()
                .join("identity-home/.rkat/session_comms_identity")
                .exists()
        );
    }
}

/// Boot the one-identity roster of the interrupted-rotation row over the mob
/// journal and the state under `state`.
async fn boot_listed_identity(
    state: &std::path::Path,
    mob_id: &str,
    identity: &AgentIdentity,
) -> meerkat_meta::UnifiedRuntime {
    let (mob_storage, mob_provenance) =
        meerkat_meta::mob_composition_manifest::persistent_mob_storage(state.join("mob.sqlite3"))
            .expect("open persistent mob journal");
    Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(test_definition_with_id(mob_id))
            .mob_storage(mob_storage, mob_provenance)
            .persistent_state(state)
            .roster_provider(Arc::new(StubRosterProvider::new(vec![durable_spec(
                identity.as_str(),
            )])))
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("boot the runtime")
}

/// A rotation a crash interrupted leaves Meta's record of it behind, and the
/// next start hands the mob no host preparation for it: Core finishes an
/// interrupted rotation from its own record, so no start waits for Meta to
/// issue it again. A listed identity whose rotation record the restart finds
/// takes its deliveries after the restart.
///
/// RED: hand the mob the identities Meta's rotation records name again at the
/// start (`host_pending_members_before_build`): the mob holds the identity for
/// a host preparation no declaration ends, and its delivery is refused.
#[tokio::test]
async fn an_interrupted_rotation_of_a_listed_identity_never_leaves_its_wakes_refused() {
    use meerkat_meta::PersistentMetadataStore as _;

    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("root");
    let mob_id = unique_builder_mob_id();
    let identity = AgentIdentity::parse("agent:rotated").unwrap();

    // The first process: its runtime, and every handle onto it, ends before
    // the restart (the topology state is one process's at a time).
    {
        let runtime = boot_listed_identity(&state, &mob_id, &identity).await;
        let identities = runtime.identity_runtime().unwrap();
        identities
            .send_awaiting_commit(
                &identity,
                &meerkat_core::ContentInput::Text("before the restart".to_string()),
            )
            .await
            .expect("the first life's turn commits");
        let generation = identities
            .status(&identity)
            .await
            .expect("the identity's status")
            .generation
            .map(meerkat_mob::Generation::get);
        drop(identities);
        // What a reset leaves behind when the process ends inside its
        // rotation: Meta's record of the rotation (as Meta 0.9.10 writes it
        // before Core is asked, or this Meta after an answer that may have
        // started it).
        let recorded_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock reads")
            .as_millis();
        runtime
            .persistent_metadata()
            .set_identity_rotation_intent(&meerkat_meta::IdentityRotationIntent {
                mob_id: runtime.mob_handle().mob_id().as_str().to_string(),
                identity: identity.as_str().to_string(),
                verb: "reset".to_string(),
                from_generation: generation,
                recorded_at_ms: u64::try_from(recorded_at_ms).expect("milliseconds fit"),
            })
            .await
            .expect("the rotation record is written");
        let shutdown = runtime.shutdown().await;
        assert!(shutdown.cleanup_completed(), "{shutdown:?}");
    }

    let runtime = boot_listed_identity(&state, &mob_id, &identity).await;
    let identities = runtime.identity_runtime().unwrap();
    assert!(identities.identity_bootstrap_status().ready);
    tokio::time::timeout(
        Duration::from_mins(1),
        identities.send_awaiting_commit(
            &identity,
            &meerkat_core::ContentInput::Text("after the restart".to_string()),
        ),
    )
    .await
    .expect("the delivery answers")
    .expect("the identity takes its delivery after the restart");
    let shutdown = runtime.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{shutdown:?}");
}
