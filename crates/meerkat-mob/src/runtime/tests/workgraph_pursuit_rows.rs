#![cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
//! Idle pursuit rows: with pursuit attached to a mob of a host that opted
//! in to the attention ledger, a committed write to a bound item or to its
//! binding is weighed through the WorkGraph's start entry, and a turn the
//! ledger says is owed is started once, for the bound member, under the
//! binding's current projection. Nothing else starts a turn.
//!
//! The members are turn-driven probes that record every model call with
//! its session and its turn overlay. Each mob has a second, sentinel
//! member bound to an item of its own: its turn after a write to that item
//! shows that every write told before it was weighed.
//!
//! A host that opted in keeps its WorkGraph in a SQLite store in a
//! temporary state directory, with its continuity witness in a second
//! temporary directory outside it, and runs the ledger's host start step
//! before it makes its pursuit.
//!
//! Who makes a binding decides what its creation owes. A goal the host
//! makes for a member in the pursue mode owes that member its first turn:
//! the ledger records the new binding as never weighed, and the creation's
//! own notice starts the turn with no second write. A binding in another
//! mode, or one its own target makes, is baselined at its item's revision
//! and owes nothing until the item is written. The rows' goals are bound in
//! the pursue mode; the sentinel's goal and the second bindings of the rows
//! with two members on one item are bound in the coordinate mode, which the
//! rows' host pursues as well.

use super::*;
use std::collections::HashSet;

const WAIT: Duration = Duration::from_secs(30);

/// Keeps every notice it is given, in order.
#[derive(Default)]
struct RecordedNotices {
    notices: std::sync::Mutex<Vec<meerkat::WorkGraphCommitNotice>>,
}

impl RecordedNotices {
    fn taken(&self) -> Vec<meerkat::WorkGraphCommitNotice> {
        std::mem::take(&mut *self.notices.lock().expect("recorded notices"))
    }
}

impl meerkat::WorkGraphCommitObserver for RecordedNotices {
    fn committed(&self, notice: meerkat::WorkGraphCommitNotice) {
        self.notices.lock().expect("recorded notices").push(notice);
    }
}

/// A commit observer that keeps a copy of each notice it is given and
/// passes the notice on to the observer it stands before. A row tells a
/// pursuit again of a write the service really made by passing on a copy
/// of that write's own notice: a row cannot make a notice.
pub(super) struct Retelling {
    told: Arc<dyn meerkat::WorkGraphCommitObserver>,
    kept: std::sync::Mutex<Vec<meerkat::WorkGraphCommitNotice>>,
    ready: std::sync::Mutex<Option<meerkat::WorkGraphDependenciesReady>>,
}

impl Retelling {
    /// `service` with a retelling observer before its own, and that
    /// observer: the writes made through the answered service are kept
    /// and told as before. A service with no observer is answered as it
    /// is, with nothing to retell.
    pub(super) fn before(
        service: &meerkat::WorkGraphService,
    ) -> (Option<Arc<Self>>, meerkat::WorkGraphService) {
        let Some(told) = service.commit_observer() else {
            return (None, service.clone());
        };
        let retelling = Arc::new(Self {
            told,
            kept: std::sync::Mutex::new(Vec::new()),
            ready: std::sync::Mutex::new(None),
        });
        let through = service.clone().with_commit_observer(retelling.clone());
        (Some(retelling), through)
    }

    /// Tell once more of the newest kept write of `item` itself (a notice
    /// that names the item, not one of its bindings), with nothing
    /// written.
    pub(super) fn tell_again_of(&self, item: &meerkat::WorkItemId) {
        let notice = self
            .kept
            .lock()
            .expect("kept notices")
            .iter()
            .rev()
            .find(|notice| notice.item_id() == item && notice.binding_id().is_none())
            .cloned()
            .expect("a write of the item was told before");
        self.told.committed(notice);
    }
}

impl meerkat::WorkGraphCommitObserver for Retelling {
    fn committed(&self, notice: meerkat::WorkGraphCommitNotice) {
        self.kept.lock().expect("kept notices").push(notice.clone());
        self.told.committed(notice);
    }

    fn dependencies_ready(&self, notice: meerkat::WorkGraphDependenciesReady) {
        *self.ready.lock().expect("kept readiness") = Some(notice.clone());
        self.told.dependencies_ready(notice);
    }

    fn attention_turn_resolved(&self, notice: meerkat::AttentionTurnResolvedNotice) {
        self.told.attention_turn_resolved(notice);
    }
}

type KeptTools = Arc<std::sync::Mutex<Vec<Arc<dyn meerkat_core::AgentToolDispatcher>>>>;

/// The attention starts whose runs a row fails: a binding and the count of
/// one of its starts.
type FailedStarts = Arc<std::sync::Mutex<HashSet<(meerkat::WorkAttentionBindingId, u64)>>>;

/// A probe member whose turn fails when it runs a start the row named
/// (`ProbeMob::fail_the_runs_of`), and is the gated probe in every other
/// turn. A failing turn waits at the gate first while the gate is armed,
/// as a turn of the probe does, and calls no model.
struct FailingProbeAgent {
    inner: OverlayProbeSessionAgent,
    failed_starts: FailedStarts,
}

impl FailingProbeAgent {
    /// Whether the turn the agent is about to run carries a start the row
    /// fails.
    fn runs_a_failed_start(&self) -> bool {
        let Ok(Some(turn)) = meerkat::workgraph_attention_started_turn_from_overlay(
            self.inner.turn_tool_overlay.as_ref(),
        ) else {
            return false;
        };
        self.failed_starts
            .lock()
            .expect("failed starts")
            .contains(&(turn.binding_id().clone(), turn.starts()))
    }

    async fn fail(&self) -> meerkat_core::error::AgentError {
        if let Some(gate) = self.inner.turn_gate.as_ref()
            && gate.armed.load(Ordering::SeqCst)
        {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        meerkat_core::error::AgentError::InternalError(
            "the row fails this run of the member".to_string(),
        )
    }
}

#[async_trait]
impl SessionAgent for FailingProbeAgent {
    async fn run_with_events(
        &mut self,
        prompt: meerkat_core::types::ContentInput,
        event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        if self.runs_a_failed_start() {
            return Err(self.fail().await);
        }
        self.inner.run_with_events(prompt, event_tx).await
    }

    async fn run_turn_with_events(
        &mut self,
        input: meerkat_session::ephemeral::SessionAgentTurnInput,
        event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        if self.runs_a_failed_start() {
            return Err(self.fail().await);
        }
        self.inner.run_turn_with_events(input, event_tx).await
    }

    fn set_skill_references(&mut self, refs: Option<Vec<meerkat_core::skills::SkillKey>>) {
        self.inner.set_skill_references(refs);
    }

    fn set_turn_tool_overlay(
        &mut self,
        overlay: Option<TurnToolOverlay>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.inner.set_turn_tool_overlay(overlay)
    }

    fn cancel(&mut self) {
        self.inner.cancel();
    }

    fn observed_session_tail(&self) -> meerkat_core::pending_continuation::ObservedSessionTailKind {
        self.inner.observed_session_tail()
    }

    fn hot_swap_llm_identity(
        &mut self,
        client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
        identity: meerkat_core::SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.inner
            .hot_swap_llm_identity(client, identity, request_policy)
    }

    fn session_id(&self) -> SessionId {
        self.inner.session_id()
    }

    fn snapshot(&self) -> SessionSnapshot {
        self.inner.snapshot()
    }

    fn session_clone(&self) -> Result<Session, meerkat_core::error::AgentError> {
        self.inner.session_clone()
    }

    fn session_transcript_authority(
        &self,
    ) -> Result<
        meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot,
        meerkat_core::error::AgentError,
    > {
        self.inner.session_transcript_authority()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn sync_session_from_durable_snapshot(
        &mut self,
        session: Session,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.inner.sync_session_from_durable_snapshot(session)
    }

    fn durable_llm_identity(&self) -> Option<meerkat_core::SessionLlmIdentity> {
        self.inner.durable_llm_identity()
    }

    fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
        self.inner.transient_turn_context_state()
    }
}

/// The gated probe builder, keeping the WorkGraph tools each member's
/// build was given. Its members fail the runs of the starts a row names.
struct ToolsKeepingProbeBuilder {
    inner: GatedOverlayProbeSessionAgentBuilder,
    kept: KeptTools,
    failed_starts: FailedStarts,
}

#[async_trait]
impl SessionAgentBuilder for ToolsKeepingProbeBuilder {
    type Agent = FailingProbeAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        self.inner.session_comms_identity_root()
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<Self::Agent, SessionError> {
        if let Some(tools) = req
            .build
            .as_ref()
            .and_then(|build| build.workgraph_tools.clone())
        {
            self.kept.lock().expect("kept tools").push(tools);
        }
        Ok(FailingProbeAgent {
            inner: self.inner.build_agent(req, event_tx).await?,
            failed_starts: Arc::clone(&self.failed_starts),
        })
    }
}

/// A mob of probe members over `host_workgraph`, and what its members'
/// model calls and builds recorded.
struct ProbeMob {
    handle: MobHandle,
    /// The mob's realm of the host's WorkGraph: the host writes through it.
    workgraph: meerkat::WorkGraphService,
    gate: Arc<TurnGate>,
    call_sessions: Arc<std::sync::Mutex<Vec<SessionId>>>,
    call_overlays: Arc<std::sync::Mutex<Vec<Option<TurnToolOverlay>>>>,
    kept_tools: KeptTools,
    /// The starts whose runs the members fail.
    failed_starts: FailedStarts,
}

impl ProbeMob {
    async fn new(label: &str, host_workgraph: &meerkat::WorkGraphService) -> Self {
        let mut definition = with_unique_mob_id(sample_definition(), label);
        // A row gives a member a prompt as a host does.
        definition
            .profiles
            .get_mut(&ProfileName::from("worker"))
            .and_then(ProfileBinding::as_inline_mut)
            .expect("worker profile")
            .external_addressable = true;
        let gate = Arc::new(TurnGate::default());
        let call_sessions = Arc::new(std::sync::Mutex::new(Vec::new()));
        let call_overlays = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept_tools = KeptTools::default();
        let failed_starts = FailedStarts::default();
        let session_service = Arc::new(meerkat_session::EphemeralSessionService::new(
            ToolsKeepingProbeBuilder {
                inner: GatedOverlayProbeSessionAgentBuilder {
                    inner: OverlayProbeSessionAgentBuilder {
                        provider_visible_tools: Arc::default(),
                        provider_turn_overlays: Arc::clone(&call_overlays),
                        provider_call_sessions: Arc::clone(&call_sessions),
                    },
                    gate: Arc::clone(&gate),
                },
                kept: Arc::clone(&kept_tools),
                failed_starts: Arc::clone(&failed_starts),
            },
            16,
        ));
        let workgraph = crate::mob_scoped_workgraph_service(host_workgraph, &definition.id)
            .expect("mob realm")
            .expect("the mob's WorkGraph service");
        let handle = MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(session_service)
            .with_workgraph_service(Some(host_workgraph.clone()))
            .allow_ephemeral_sessions(true)
            .create()
            .await
            .expect("create the probe mob");
        Self {
            handle,
            workgraph,
            gate,
            call_sessions,
            call_overlays,
            kept_tools,
            failed_starts,
        }
    }

    /// From now on every run of start `starts` of `binding` fails in the
    /// member that runs it, each time it is staged.
    fn fail_the_runs_of(&self, binding: &meerkat::WorkAttentionBindingId, starts: u64) {
        self.failed_starts
            .lock()
            .expect("failed starts")
            .insert((binding.clone(), starts));
    }

    /// The started attention turn the last model call of the member on
    /// `session` ran under, as its overlay carries it.
    fn last_started_turn(&self, session: &SessionId) -> Option<meerkat::StartedAttentionTurn> {
        let sessions = self.call_sessions.lock().expect("call sessions");
        let overlays = self.call_overlays.lock().expect("call overlays");
        let last = sessions.iter().rposition(|called| called == session)?;
        meerkat::workgraph_attention_started_turn_from_overlay(overlays.get(last)?.as_ref())
            .expect("the carried turn is readable")
    }

    /// Spawn one turn-driven member and answer its identity and session.
    async fn spawn(&self, name: &str) -> (AgentIdentity, SessionId) {
        let identity = AgentIdentity::from(name);
        let mut spec = SpawnMemberSpec::new(ProfileName::from("worker"), identity.clone());
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        self.handle
            .spawn_spec(spec)
            .await
            .expect("spawn a turn-driven member");
        let session = self
            .handle
            .resolve_bridge_session_id(&identity)
            .await
            .expect("a session-bound member");
        (identity, session)
    }

    fn owner_target(&self, member: &AgentIdentity) -> meerkat::GoalAttentionTarget {
        crate::lower_agent_identity_attention_target(self.handle.mob_id(), member)
            .expect("the member's owner target")
    }

    /// The host makes a goal whose attention is bound to `target` in the
    /// pursue mode: its creation owes the target its first turn.
    async fn goal(
        &self,
        title: &str,
        target: meerkat::GoalAttentionTarget,
    ) -> meerkat::GoalCreateResult {
        self.goal_in_mode(title, target, meerkat::WorkAttentionMode::Pursue)
            .await
    }

    /// The host makes a goal whose attention is bound to `target` in
    /// `mode`. In a mode other than pursue the creation owes nothing: the
    /// binding's record is baselined at the item's revision.
    async fn goal_in_mode(
        &self,
        title: &str,
        target: meerkat::GoalAttentionTarget,
        mode: meerkat::WorkAttentionMode,
    ) -> meerkat::GoalCreateResult {
        self.workgraph
            .create_goal(meerkat::GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: title.to_string(),
                description: None,
                target,
                mode,
                completion_policy: meerkat::WorkCompletionPolicy::SelfAttest,
                delegated_authority: meerkat::AttentionDelegatedAuthority::AddEvidence,
                projection_policy: meerkat::AttentionProjectionPolicy::default(),
            })
            .await
            .expect("the host makes the goal")
    }

    /// A revision of `item` written through `service`.
    async fn revise_through(
        &self,
        service: &meerkat::WorkGraphService,
        item: &meerkat::WorkItemId,
        text: &str,
    ) {
        let current = service
            .get(None, None, item.clone())
            .await
            .expect("read the item");
        let revision: meerkat::UpdateWorkItemRequest = serde_json::from_value(serde_json::json!({
            "id": item,
            "expected_revision": current.revision,
            "description": text,
        }))
        .expect("an item revision");
        service.update(revision).await.expect("revise the item");
    }

    /// The host revises `item`.
    async fn revise(&self, item: &meerkat::WorkItemId, text: &str) {
        self.revise_through(&self.workgraph, item, text).await;
    }

    async fn projection(
        &self,
        goal: &meerkat::GoalCreateResult,
    ) -> meerkat::AttentionContextProjection {
        self.workgraph
            .attention_projection(meerkat::AttentionProjectionRequest {
                binding_id: goal.attention.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the binding's projection")
            .projection
    }

    /// How often the model of the member on `session` was called.
    fn calls(&self, session: &SessionId) -> usize {
        self.call_sessions
            .lock()
            .expect("call sessions")
            .iter()
            .filter(|called| *called == session)
            .count()
    }

    /// Wait until the model of the member on `session` was called `count`
    /// times.
    async fn wait_calls(&self, session: &SessionId, count: usize) {
        tokio::time::timeout(WAIT, async {
            while self.calls(session) < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the member on {session} was called {} time(s), {count} expected",
                self.calls(session)
            )
        });
    }

    /// The projection the last model call of the member on `session` ran
    /// under.
    fn last_projection(&self, session: &SessionId) -> Option<meerkat::AttentionContextProjection> {
        let sessions = self.call_sessions.lock().expect("call sessions");
        let overlays = self.call_overlays.lock().expect("call overlays");
        let last = sessions.iter().rposition(|called| called == session)?;
        let overlay = overlays.get(last)?.as_ref()?;
        meerkat::workgraph_attention_projection_from_overlay(Some(overlay))
            .expect("decode the attention projection of the turn's overlay")
    }
}

/// A probe mob with pursuit attached, and its sentinel member.
struct Pursued {
    mob: ProbeMob,
    pursuit: crate::WorkGraphPursuit,
    /// The targets the host's predicate says no to.
    not_pursued: Arc<std::sync::Mutex<HashSet<String>>>,
    /// The targets the host's predicate panics for.
    dies_for: Arc<std::sync::Mutex<HashSet<String>>>,
    /// The notices of the host's writes, kept so that a row can tell the
    /// pursuit of one again. None on a host whose pursuit is told of no
    /// write.
    retelling: Option<Arc<Retelling>>,
    sentinel_session: SessionId,
    sentinel_item: meerkat::WorkItemId,
    /// The state directory of a host that opted in and the directory of
    /// its continuity witness, kept for the row's life.
    _host_directories: Option<(tempfile::TempDir, tempfile::TempDir)>,
}

/// The WorkGraph service of a host that opted in to the attention ledger:
/// a SQLite store in a state directory of its own, the host's continuity
/// witness in a directory outside it, and the ledger's host start step run,
/// which holds the witness and makes the ledger. Answers the service and
/// the two directories.
pub(super) async fn opted_in_host_service() -> (
    meerkat::WorkGraphService,
    (tempfile::TempDir, tempfile::TempDir),
) {
    let state = tempfile::tempdir().expect("the host's state directory");
    let witness = tempfile::tempdir().expect("the directory of the host's continuity witness");
    let store = Arc::new(
        meerkat::SqliteWorkGraphStore::open(state.path().join("workgraph.sqlite"))
            .expect("open the host's WorkGraph store"),
    );
    let host = meerkat::AttentionLedgerHost::of_sqlite_store(
        Arc::clone(&store),
        meerkat::AttentionLedgerOptIn::OptedIn,
    )
    .with_continuity_witness_place(Some(
        meerkat::AttentionContinuityWitnessPlace::in_directory(
            witness.path(),
            state.path(),
            "pursuit-rows",
        ),
    ));
    let service = meerkat::WorkGraphService::with_scope(
        store,
        "pursuit-rows-realm",
        meerkat::WorkNamespace::new("goals").expect("namespace"),
    )
    .with_attention_ledger_host(host);
    service
        .run_attention_ledger_host_start()
        .await
        .expect("the ledger's host start step");
    (service, (state, witness))
}

impl Pursued {
    /// A mob of a host that opted in to the attention ledger, whose
    /// pursuit is made and, with `attached`, attached. The sentinel and its
    /// goal are made before the pursuit is attached.
    async fn new(label: &str, attached: bool) -> Self {
        Self::of_host(label, attached, true).await
    }

    /// The same mob on a host that did not opt in: its WorkGraph is in
    /// memory and has no ledger, and its pursuit is told of no write.
    async fn opted_out(label: &str, attached: bool) -> Self {
        Self::of_host(label, attached, false).await
    }

    async fn of_host(label: &str, attached: bool, opted_in: bool) -> Self {
        let not_pursued = Arc::new(std::sync::Mutex::new(HashSet::<String>::new()));
        let excluded = Arc::clone(&not_pursued);
        let dies_for = Arc::new(std::sync::Mutex::new(HashSet::<String>::new()));
        let doomed = Arc::clone(&dies_for);
        let (host_service, host_directories) = if opted_in {
            let (service, directories) = opted_in_host_service().await;
            (service, Some(directories))
        } else {
            (
                meerkat::WorkGraphService::with_scope(
                    Arc::new(meerkat::MemoryWorkGraphStore::new()),
                    "pursuit-rows-realm",
                    meerkat::WorkNamespace::new("goals").expect("namespace"),
                ),
                None,
            )
        };
        let pursuit = crate::WorkGraphPursuit::new(
            host_service,
            Arc::new(move |binding: &meerkat::WorkAttentionBinding| {
                let key = binding.target.target_key();
                let dies = doomed.lock().expect("dies for").contains(&key);
                assert!(
                    !dies,
                    "the host's predicate dies for the binding onto {key}"
                );
                !excluded.lock().expect("not pursued").contains(&key)
            }),
        );
        assert_eq!(
            pursuit.weighs_writes(),
            opted_in,
            "a pursuit is told of writes on a host that opted in, and on no other"
        );
        // The host's writes go through a copy of the pursuit's service
        // that keeps each notice before the pursuit is told of it.
        let (retelling, host_writes) = Retelling::before(pursuit.workgraph_service());
        let mob = ProbeMob::new(label, &host_writes).await;
        let (sentinel, sentinel_session) = mob.spawn("sentinel").await;
        // Not pursued until the pursuit is attached: its creation must start
        // no turn in any row.
        let sentinel_target = mob.owner_target(&sentinel);
        not_pursued
            .lock()
            .expect("not pursued")
            .insert(sentinel_target.to_attention_target().target_key());
        // Bound in the coordinate mode: its creation owes nothing, so every
        // turn the sentinel takes is for a write a row made to settle.
        let sentinel_item = mob
            .goal_in_mode(
                "the sentinel's goal",
                sentinel_target.clone(),
                meerkat::WorkAttentionMode::Coordinate,
            )
            .await
            .item
            .id;
        let pursued = Self {
            mob,
            pursuit,
            not_pursued,
            dies_for,
            retelling,
            sentinel_session,
            sentinel_item,
            _host_directories: host_directories,
        };
        if attached {
            pursued.attach();
        }
        pursued
    }

    /// Wait until no active binding of the mob's realm has a start
    /// outstanding: every turn that was started has its end recorded. A row
    /// calls this where what it reads or counts next must not depend on a
    /// turn that is still ending.
    async fn no_start_outstanding(&self) {
        tokio::time::timeout(WAIT, async {
            loop {
                let bindings = self
                    .mob
                    .workgraph
                    .list_attention(meerkat::AttentionListRequest {
                        realm_id: None,
                        namespace: None,
                        target: None,
                        status: Some(meerkat::WorkAttentionStatus::Active),
                    })
                    .await
                    .expect("list the active bindings")
                    .attention;
                let mut outstanding = false;
                for binding in bindings {
                    let read = self
                        .mob
                        .workgraph
                        .goal_attention_status(meerkat::GoalStatusRequest {
                            binding_id: binding.binding_id.clone(),
                            realm_id: None,
                            namespace: None,
                        })
                        .await
                        .expect("the goal status read")
                        .attention_weighing;
                    if matches!(
                        read,
                        Some(meerkat::AttentionWeighingView::Row {
                            record: meerkat::AttentionWeighingRecordValue::Started,
                            ..
                        })
                    ) {
                        outstanding = true;
                    }
                }
                if !outstanding {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("every started turn has its end recorded");
    }

    /// Attach the pursuit, and let the sentinel's binding be pursued from
    /// here on.
    fn attach(&self) {
        self.pursuit
            .attach(&self.mob.handle)
            .expect("attach the pursuit");
        self.not_pursued.lock().expect("not pursued").clear();
    }

    /// From now on the host's predicate panics when it is asked about the
    /// binding onto `target`.
    fn die_for(&self, target: &meerkat::GoalAttentionTarget) {
        self.dies_for
            .lock()
            .expect("dies for")
            .insert(target.to_attention_target().target_key());
    }

    /// The host says the binding onto `target` is not pursued.
    fn do_not_pursue(&self, target: &meerkat::GoalAttentionTarget) {
        self.not_pursued
            .lock()
            .expect("not pursued")
            .insert(target.to_attention_target().target_key());
    }

    /// Wait until every write told so far was weighed: the sentinel takes a
    /// turn for a write made now, and a turn another member was handed
    /// meanwhile has had time to call its model.
    async fn settled(&self) {
        let before = self.mob.calls(&self.sentinel_session);
        self.mob
            .revise(&self.sentinel_item, &format!("settle {before}"))
            .await;
        self.mob
            .wait_calls(&self.sentinel_session, before + 1)
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    /// Tell the pursuit once more of the newest write to `item` that the
    /// host made, by a copy of that write's own notice, with nothing
    /// written: the projection of every binding of the item is what it
    /// was.
    fn tell_again(&self, item: &meerkat::WorkItem) {
        self.retelling
            .as_ref()
            .expect("the pursuit's service has its observer")
            .tell_again_of(&item.id);
    }
}

/// Keep an attempt outstanding without admitting it to the session. The
/// probe has ephemeral sessions, so the host start pass cannot hand it
/// over again under a claim of durable deduplication.
struct HeldBeforeAdmission;

#[async_trait]
impl meerkat::AttentionTurnHandOver for HeldBeforeAdmission {
    type Error = MobError;

    async fn hand_over(
        &self,
        _turn: &meerkat::StartedAttentionTurn,
    ) -> Result<(), meerkat::AttentionTurnHandOverError<MobError>> {
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum CloseBesideStart {
    None,
    ByOwnerWhileAttached,
    ByAnotherBeforeStart,
    ByAnotherWhileDetached,
}

/// Withdrawal of a start leaves its count spent. The pursuit should ask
/// again at resolution only if a newer cause waits behind that start.
async fn withdrawal_on_reattach(close: CloseBesideStart) {
    use meerkat::AttentionStartPassDecision as Decision;
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-withdraw-on-reattach", false).await;
    let mob = &pursued.mob;
    let (member, session) = mob.spawn("owner").await;
    let (other, _) = mob.spawn("other").await;
    let base = mob.calls(&session);
    let goal = mob.goal("held goal", mob.owner_target(&member)).await;
    let release_dependency = async |by: Writer| {
        let writer = by.service(&pursued, &member, &other);
        let blocker = writer
            .create(meerkat::CreateWorkItemRequest {
                title: "blocker".into(),
                ..Default::default()
            })
            .await
            .expect("create blocker");
        writer
            .link(meerkat::LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: meerkat::WorkEdgeKind::Blocks,
                from_id: blocker.id.clone(),
                to_id: goal.item.id.clone(),
            })
            .await
            .expect("link blocker");
        writer
            .close(meerkat::CloseWorkItemRequest {
                id: blocker.id,
                realm_id: None,
                namespace: None,
                expected_revision: blocker.revision,
                status: meerkat::WorkStatus::Completed,
            })
            .await
            .expect("close final blocker");
    };
    if matches!(close, CloseBesideStart::ByAnotherBeforeStart) {
        release_dependency(Writer::AnotherMember).await;
    }
    let started = mob
        .workgraph
        .offer_owed_attention_turn(
            &goal.item,
            &goal.attention,
            &session.to_string(),
            &HeldBeforeAdmission,
        )
        .await;
    let turn = match started {
        Ok(meerkat::AttentionTurnStart::HandedOver(turn)) => turn,
        other => panic!("expected a held start, got {other:?}"),
    };
    if matches!(close, CloseBesideStart::ByAnotherWhileDetached) {
        release_dependency(Writer::AnotherMember).await;
    }
    pursued.attach();
    let pass = complete_pass(&pursued, None).await;
    assert_eq!(
        pass.bindings
            .iter()
            .find(|asked| asked.binding_id == goal.attention.binding_id)
            .map(|asked| asked.decision.clone()),
        Some(Decision::AlreadyStarted { starts: Some(1) })
    );
    if matches!(close, CloseBesideStart::ByOwnerWhileAttached) {
        release_dependency(Writer::ThePursuerItself).await;
    }
    if matches!(
        close,
        CloseBesideStart::ByOwnerWhileAttached | CloseBesideStart::ByAnotherBeforeStart
    ) {
        let observer = pursued.retelling.as_ref().expect("opted in");
        let hint = observer
            .ready
            .lock()
            .expect("kept readiness")
            .clone()
            .expect("the actual close supplied a readiness hint");
        observer.told.dependencies_ready(hint);
    }
    let drained = async || {
        let guards = &mob.handle.work_guards;
        tokio::time::timeout(WAIT, async {
            while guards.open() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("work still guarded by {:?}", guards.open_labels()));
        assert_eq!(guards.lost(), 0);
    };
    drained().await;
    assert_eq!(mob.calls(&session), base);
    assert_eq!(
        weighing_row(&pursued, &goal).await,
        (Record::Started, 1, goal.item.revision)
    );
    mob.workgraph
        .withdraw_attention_turn_start(&turn)
        .await
        .expect("the held start was never admitted");
    drained().await;
    pursued.no_start_outstanding().await;
    let (record, starts, revision) = weighing_row(&pursued, &goal).await;
    if matches!(close, CloseBesideStart::ByAnotherWhileDetached) {
        assert_eq!(
            (record, starts, revision),
            (Record::Weighed, 2, goal.item.revision)
        );
        assert_eq!(mob.calls(&session), base + 1);
    } else {
        assert_eq!((record, starts), (Record::NeverWeighed, 1));
        assert_eq!(mob.calls(&session), base);
    }
    mob.handle.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn reattaching_alone_does_not_retry_a_withdrawn_start() {
    withdrawal_on_reattach(CloseBesideStart::None).await;
}

#[tokio::test]
async fn the_owners_own_ready_hint_does_not_retry_a_withdrawn_start() {
    withdrawal_on_reattach(CloseBesideStart::ByOwnerWhileAttached).await;
}

#[tokio::test]
async fn a_delayed_hint_included_in_the_start_does_not_retry_it_on_withdrawal() {
    withdrawal_on_reattach(CloseBesideStart::ByAnotherBeforeStart).await;
}

#[tokio::test]
async fn a_new_ready_transition_while_detached_survives_an_outstanding_start() {
    withdrawal_on_reattach(CloseBesideStart::ByAnotherWhileDetached).await;
}

/// A different member closes a blocker while the owner's turn is running.
/// The hint and its duplicate leave one check at resolution and exactly
/// one more turn, even at the same item revision.
#[tokio::test]
async fn duplicate_dependency_hints_behind_a_running_turn_recheck_the_ledger_once() {
    use std::sync::atomic::AtomicUsize;
    let (host, _dirs) = opted_in_host_service().await;
    let asks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asks);
    let pursuit = crate::WorkGraphPursuit::new(
        host,
        Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            true
        }),
    );
    let (observer, writes) = Retelling::before(pursuit.workgraph_service());
    let observer = observer.expect("opted in");
    let mob = ProbeMob::new("pursuit-duplicate-readiness", &writes).await;
    let (owner, session) = mob.spawn("owner").await;
    let (other, _) = mob.spawn("other").await;
    let base = mob.calls(&session);
    pursuit.attach(&mob.handle).expect("start pursuit");
    tokio::time::timeout(WAIT, async {
        while !pursuit
            .host_start_pass(mob.handle.mob_id())
            .is_some_and(|pass| pass.complete)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("empty start pass");

    mob.gate.armed.store(true, Ordering::SeqCst);
    let goal = mob.goal("held goal", mob.owner_target(&owner)).await;
    tokio::time::timeout(WAIT, mob.gate.entered.notified())
        .await
        .expect("turn held");
    mob.gate.armed.store(false, Ordering::SeqCst);
    let writer = mob
        .workgraph
        .clone()
        .with_commit_origin(meerkat::WorkGraphCommitOrigin::Member(
            crate::lower_agent_identity_owner_key(mob.handle.mob_id(), &other).expect("member key"),
        ));
    let blocker = writer
        .create(meerkat::CreateWorkItemRequest {
            title: "dependency".into(),
            ..Default::default()
        })
        .await
        .expect("create");
    writer
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: blocker.id.clone(),
            to_id: goal.item.id.clone(),
        })
        .await
        .expect("link");

    let drained = async || {
        tokio::time::timeout(WAIT, async {
            while mob
                .handle
                .work_guards
                .open_labels()
                .contains(&"workgraph_pursuit_notice")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("pursuit weighed the notices");
        assert_eq!(mob.handle.work_guards.lost(), 0);
        asks.load(Ordering::SeqCst)
    };
    let before = drained().await;
    writer
        .close(meerkat::CloseWorkItemRequest {
            id: blocker.id,
            realm_id: None,
            namespace: None,
            expected_revision: blocker.revision,
            status: meerkat::WorkStatus::Completed,
        })
        .await
        .expect("other member completes the blocker");
    assert_eq!(drained().await, before + 1);
    let hint = observer
        .ready
        .lock()
        .expect("kept readiness")
        .clone()
        .expect("the actual committed hint");
    observer.told.dependencies_ready(hint);
    assert_eq!(drained().await, before + 2);
    assert_eq!(mob.calls(&session), base);

    mob.gate.release.notify_one();
    mob.wait_calls(&session, base + 2).await;
    tokio::time::timeout(WAIT, async {
        while asks.load(Ordering::SeqCst) < before + 3 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("resolution asks once even at the same revision");
    assert_eq!(drained().await, before + 3);
    mob.handle.shutdown().await.expect("shutdown");
    assert_eq!(mob.calls(&session), base + 2);
}

/// The host binds a goal to an idle member and later revises the item. The
/// goal's creation (a write of the item and of the binding, told twice)
/// starts one turn of the member: a binding the host makes in the pursue
/// mode owes its member the first turn, with no second write and no input
/// given to the member by anyone. The revision after it starts one more,
/// each under the projection the store holds then. Nothing else starts a
/// turn: no time that passes, no write of another item, and no write that
/// is told a second time. A goal the host binds in a mode whose creation
/// owes nothing starts no turn until its item is written.
#[tokio::test]
async fn a_host_write_starts_one_turn_of_the_bound_idle_member_under_the_current_projection() {
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-one-turn", true).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let (baselined, baselined_session) = pursued.mob.spawn("baselined").await;
    let base = pursued.mob.calls(&session);
    let baselined_base = pursued.mob.calls(&baselined_session);

    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    let prepared = crate::runtime::workgraph_pursuit::ProjectionRevisions::from(
        &pursued.mob.projection(&goal).await,
    );
    assert!(prepared.matches(&goal.attention, &goal.item));
    let mut newer_binding = goal.attention.clone();
    newer_binding.machine_state.revision += 1;
    assert!(!prepared.matches(&newer_binding, &goal.item));

    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 1,
        "a goal's creation, told for its item and for its binding, starts one turn"
    );
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await),
        "the turn runs under the binding's current projection"
    );
    pursued.no_start_outstanding().await;
    assert_eq!(
        weighing_row(&pursued, &goal).await,
        (Record::Weighed, 1, goal.item.revision),
        "the creation's turn is the binding's first start, and its end is recorded"
    );

    pursued
        .mob
        .revise(&goal.item.id, "revised by the host")
        .await;
    let revised = pursued
        .mob
        .workgraph
        .get(None, None, goal.item.id.clone())
        .await
        .expect("revised item");
    assert!(
        !prepared.matches(&goal.attention, &revised),
        "a projection read before the write must not consume the new start"
    );
    let fresh = crate::runtime::workgraph_pursuit::ProjectionRevisions::from(
        &pursued.mob.projection(&goal).await,
    );
    assert!(fresh.matches(&goal.attention, &revised));
    pursued.mob.wait_calls(&session, base + 2).await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 2,
        "a revision starts one turn, and nothing after it starts another"
    );
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await),
        "the second turn runs under the projection of the revised item"
    );

    // The same write told again: the record is weighed at the item's
    // revision, so the entry owes nothing for it.
    pursued.tell_again(&goal.item);
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 2,
        "a write told again for an item nobody wrote since starts no turn"
    );

    // A binding in a mode whose creation owes nothing: no turn until the
    // item is written.
    let other = pursued
        .mob
        .goal_in_mode(
            "work bound in the coordinate mode",
            pursued.mob.owner_target(&baselined),
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&baselined_session),
        baselined_base,
        "the creation of a binding in the coordinate mode owes no turn"
    );
    pursued
        .mob
        .revise(&other.item.id, "revised by the host")
        .await;
    pursued
        .mob
        .wait_calls(&baselined_session, baselined_base + 1)
        .await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&baselined_session),
        baselined_base + 1,
        "its first write starts one turn"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// The owner has already weighed this revision. Only the last completion
/// makes the goal ready, and it does so on the blocker's event. Count
/// actual turns independently of the fact. On the next blocking cycle at
/// the very same revision the host misses the notice and must recover the
/// turn from the store on its start pass.
#[tokio::test]
async fn the_last_blocker_closing_resumes_a_weighed_goal_once_per_ready_transition() {
    use meerkat::{AttentionWeighingRecordValue as Record, WorkGraphEventKind, WorkGraphFact};

    let pursued = Pursued::new("pursuit-last-blocker", true).await;
    let owner = a_pursuer_at_rest(&pursued, "owner").await;
    let (other, _) = pursued.mob.spawn("other").await;
    let writer = Writer::AnotherMember.service(&pursued, &owner.member, &other);
    let item = &owner.goal.item;
    let add_blocker = async |title: &str| {
        let blocker = writer
            .create(meerkat::CreateWorkItemRequest {
                title: title.to_owned(),
                ..Default::default()
            })
            .await
            .expect("create blocker");
        writer
            .link(meerkat::LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: meerkat::WorkEdgeKind::Blocks,
                from_id: blocker.id.clone(),
                to_id: item.id.clone(),
            })
            .await
            .expect("block the weighed goal");
        blocker
    };
    let complete = async |blocker: &meerkat::WorkItem, ready: bool| {
        writer
            .close(meerkat::CloseWorkItemRequest {
                id: blocker.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: blocker.revision,
                status: meerkat::WorkStatus::Completed,
            })
            .await
            .expect("complete blocker");
        let events = writer.events(Default::default()).await.expect("events");
        let closed = events
            .iter()
            .find(|event| {
                event.kind == WorkGraphEventKind::Closed
                    && event.item_id.as_ref() == Some(&blocker.id)
            })
            .expect("the blocker's close is committed");
        let facts = closed
            .facts
            .iter()
            .filter_map(|fact| match fact {
                WorkGraphFact::ItemReady {
                    item_id,
                    item_revision,
                } if *item_id == item.id => Some(*item_revision),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(facts, if ready { vec![item.revision] } else { vec![] });
        assert_eq!(
            writer
                .ready(Default::default())
                .await
                .expect("ready items")
                .iter()
                .any(|work| work.id == item.id),
            ready
        );
        assert_eq!(
            writer
                .get(None, None, item.id.clone())
                .await
                .expect("goal")
                .revision,
            item.revision
        );
    };
    let observed = async || {
        // Each notice takes a guard before the writer returns and releases
        // it after weighing. Avoid another write to trigger progress.
        let guards = &pursued.mob.handle.work_guards;
        tokio::time::timeout(WAIT, async {
            while guards.open() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("work still guarded by {:?}", guards.open_labels()));
        assert_eq!(guards.lost(), 0);
        pursued.no_start_outstanding().await;
        (
            pursued.mob.calls(&owner.session) - owner.base,
            weighing_row(&pursued, &owner.goal).await,
        )
    };
    let initial = (0, (Record::Weighed, 1, item.revision));
    let once = (1, (Record::Weighed, 2, item.revision));
    let twice = (2, (Record::Weighed, 3, item.revision));
    let first = add_blocker("first").await;
    let last = add_blocker("last").await;
    assert_eq!(observed().await, initial);
    complete(&first, false).await;
    pursued.tell_again(&first);
    assert_eq!(observed().await, initial, "one blocker remains");

    complete(&last, true).await;
    let live = observed().await;
    pursued.tell_again(&last);
    pursued.tell_again(item);
    let replay = observed().await;
    let previous = complete_pass(&pursued, None).await;
    pursued.attach();
    complete_pass(&pursued, Some(&previous.pass_id)).await;
    let restart = observed().await;
    let after_live = start_pass_read(&pursued, &owner.goal).await;

    let next = add_blocker("next cycle").await;
    let reblocked = observed().await;
    pursued.pursuit.forget(pursued.mob.handle.mob_id());
    complete(&next, true).await;
    pursued.attach();
    complete_pass(&pursued, None).await;
    let recovered = observed().await;
    let after_miss = start_pass_read(&pursued, &owner.goal).await;
    pursued.tell_again(&next);
    let repeated = observed().await;
    pursued.mob.handle.shutdown().await.expect("shutdown");

    assert_eq!(
        [live, replay, restart, reblocked, recovered, repeated],
        [once, once, once, once, twice, twice],
        "follow-up model calls and ledger after live close, replay, restart, reblock, missed close recovery and replay. Start passes {after_live:?}, {after_miss:?}"
    );
}

/// Two revisions while the member's turn runs find that turn in their way:
/// the ledger records no second start while one is outstanding. When the
/// turn ends the entry is asked once more, and the member takes one turn
/// for both revisions, under the projection of the item as last revised.
/// The next write of the item starts one more turn.
#[tokio::test]
async fn two_revisions_while_the_member_runs_start_one_turn_for_the_newer() {
    let pursued = Pursued::new("pursuit-while-running", true).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);

    pursued.mob.gate.armed.store(true, Ordering::SeqCst);
    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    tokio::time::timeout(WAIT, pursued.mob.gate.entered.notified())
        .await
        .expect("the member's first turn is running");
    pursued.mob.gate.armed.store(false, Ordering::SeqCst);

    pursued.mob.revise(&goal.item.id, "first revision").await;
    pursued.settled().await;
    pursued.mob.revise(&goal.item.id, "second revision").await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base,
        "the held turn has not called its model yet, and nothing ran beside it"
    );

    pursued.mob.gate.release.notify_one();
    pursued.mob.wait_calls(&session, base + 2).await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 2,
        "after the held turn the member takes one turn for the two revisions that found it \
         in their way"
    );
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await),
        "that turn runs under the projection of the item as last revised"
    );

    pursued.mob.revise(&goal.item.id, "third revision").await;
    pursued.mob.wait_calls(&session, base + 3).await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 3,
        "the next write of the item starts one turn"
    );
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await),
        "that turn runs under the current projection"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A host's prompt and a write that both arrive while the member's turn
/// runs. The prompt waits in the member's session; the write finds the
/// running turn in its way, and the entry is asked once more when that
/// turn ends, which hands over a continuation behind the prompt. The
/// member takes two turns after the held one, the prompt's and the
/// continuation's. The row asserts the facts of one run as one value: the
/// model calls after the held turn, whether the last call ran under the
/// current projection, and how the prompt's turn ended.
#[tokio::test]
async fn a_prompt_and_a_continuation_that_wait_together_take_two_turns() {
    let pursued = Pursued::new("pursuit-beside-a-prompt", true).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);

    pursued.mob.gate.armed.store(true, Ordering::SeqCst);
    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    tokio::time::timeout(WAIT, pursued.mob.gate.entered.notified())
        .await
        .expect("the member's first turn is running");
    pursued.mob.gate.armed.store(false, Ordering::SeqCst);

    let prompt = pursued
        .mob
        .handle
        .member(&member)
        .await
        .expect("member handle")
        .start_turn(
            ContentInput::Text("a question from the host".to_string()),
            HandlingMode::Queue,
            crate::MemberTurnOptions::new(),
            None,
        )
        .await
        .expect("the host's prompt is admitted and waits");
    pursued
        .mob
        .revise(&goal.item.id, "revised by the host")
        .await;
    pursued.settled().await;

    pursued.mob.gate.release.notify_one();
    let prompt_ended = tokio::time::timeout(WAIT, prompt.wait())
        .await
        .expect("the prompt's turn ends");
    pursued.settled().await;
    let calls_after_the_held_turn = pursued.mob.calls(&session) - base - 1;
    let last_ran_under_the_current_projection =
        pursued.mob.last_projection(&session) == Some(pursued.mob.projection(&goal).await);
    assert_eq!(
        (
            calls_after_the_held_turn,
            last_ran_under_the_current_projection,
            prompt_ended
                .as_ref()
                .map(|_| ())
                .map_err(ToString::to_string),
        ),
        (2, true, Ok(())),
        "the prompt and the continuation are two turns, the prompt's own and the continuation's"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A close of the item after a turn's start was recorded and handed over
/// and before the turn is applied. The member runs a prompt's turn when the
/// write arrives, so the continuation waits behind it; the host then closes
/// the item. When the continuation's turn comes it is refused before it
/// runs, because its projection is no longer the binding's: it calls no
/// model.
#[tokio::test]
async fn a_close_before_a_continuation_is_applied_starts_no_turn() {
    let pursued = Pursued::new("pursuit-closed-before-apply", true).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let created = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    // The creation's own turn runs and ends first.
    pursued.mob.wait_calls(&session, created + 1).await;
    pursued.settled().await;
    pursued.no_start_outstanding().await;
    let base = pursued.mob.calls(&session);

    // The member is held in a prompt's turn.
    pursued.mob.gate.armed.store(true, Ordering::SeqCst);
    let prompt = pursued
        .mob
        .handle
        .member(&member)
        .await
        .expect("member handle")
        .start_turn(
            ContentInput::Text("a question from the host".to_string()),
            HandlingMode::Queue,
            crate::MemberTurnOptions::new(),
            None,
        )
        .await
        .expect("the host's prompt is admitted");
    tokio::time::timeout(WAIT, pursued.mob.gate.entered.notified())
        .await
        .expect("the prompt's turn is running");
    pursued.mob.gate.armed.store(false, Ordering::SeqCst);

    // The write owes a turn: its start is recorded and handed over, and
    // the continuation waits behind the prompt's turn.
    pursued
        .mob
        .revise(&goal.item.id, "revised by the host")
        .await;
    pursued.settled().await;
    let current = pursued
        .mob
        .workgraph
        .get(None, None, goal.item.id.clone())
        .await
        .expect("read the item");
    pursued
        .mob
        .workgraph
        .close(meerkat::CloseWorkItemRequest {
            id: goal.item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: current.revision,
            status: meerkat::WorkStatus::Cancelled,
        })
        .await
        .expect("the host closes the item");
    pursued.settled().await;

    pursued.mob.gate.release.notify_one();
    tokio::time::timeout(WAIT, prompt.wait())
        .await
        .expect("the prompt's turn ends")
        .expect("the prompt's turn ran");
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 1,
        "only the prompt's turn calls the model: the continuation of the closed item is \
         refused before it runs"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A host membership source that admits exactly the configured owner to the audience.
struct ReviewAudience {
    reader: std::sync::Mutex<Option<meerkat::WorkOwnerKey>>,
    audience: meerkat::WorkAudience,
}

#[async_trait::async_trait]
impl meerkat::WorkGraphAudienceMembership for ReviewAudience {
    async fn grant_for(
        &self,
        caller: &meerkat::WorkOwnerKey,
    ) -> Result<meerkat::WorkGraphAudienceGrant, meerkat::WorkGraphError> {
        let allowed = self.reader.lock().expect("reader").as_ref() == Some(caller);
        Ok(meerkat::WorkGraphAudienceGrant::member_of(
            allowed.then(|| self.audience.clone()),
        ))
    }
}

#[tokio::test]
async fn the_start_pass_pursues_a_confidential_goal_only_for_a_target_in_its_audience() {
    let (host, _directories) = opted_in_host_service().await;
    host.store()
        .opt_into_named_audiences()
        .await
        .expect("enable audiences");
    let audience = meerkat::WorkAudience::new("reviewers").expect("valid audience");
    let membership = Arc::new(ReviewAudience {
        reader: Default::default(),
        audience: audience.clone(),
    });
    let host = host.with_audience_membership(membership.clone());
    let pursuit = crate::WorkGraphPursuit::new(host, Arc::new(|_| true));
    let mob = ProbeMob::new("pursuit-audience-at-start", pursuit.workgraph_service()).await;
    let (inside, inside_session) = mob.spawn("inside").await;
    let (outside, outside_session) = mob.spawn("outside").await;
    *membership.reader.lock().expect("reader") = Some(
        crate::lower_agent_identity_owner_key(mob.handle.mob_id(), &inside).expect("member key"),
    );
    let allowed = mob.goal("inside goal", mob.owner_target(&inside)).await;
    let withheld = mob.goal("outside goal", mob.owner_target(&outside)).await;
    let writer = mob
        .workgraph
        .clone()
        .with_audience_grant(meerkat::WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    for goal in [&allowed, &withheld] {
        writer
            .set_audience(
                None,
                None,
                goal.item.id.clone(),
                goal.item.revision,
                Some(audience.clone()),
            )
            .await
            .expect("restrict goal before attachment");
    }
    let before_inside = mob.calls(&inside_session);
    let before_outside = mob.calls(&outside_session);
    pursuit.attach(&mob.handle).expect("attach");
    let pass = tokio::time::timeout(WAIT, async {
        loop {
            if let Some(pass) = pursuit.host_start_pass(mob.handle.mob_id())
                && pass.complete
            {
                break pass;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("start pass completes");
    assert!(
        pass.bindings
            .iter()
            .any(|entry| entry.binding_id == allowed.attention.binding_id
                && matches!(
                    entry.decision,
                    meerkat::AttentionStartPassDecision::HandedOver { starts: 1 }
                )),
        "the target in the audience must be handed its owed turn"
    );
    mob.wait_calls(&inside_session, before_inside + 1).await;
    let read = writer
        .goal_attention_status(meerkat::GoalStatusRequest {
            binding_id: withheld.attention.binding_id,
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("host reads the excluded target's ledger record");
    assert!(
        matches!(
            read.attention_weighing,
            Some(meerkat::AttentionWeighingView::Row { starts: 0, .. })
        ),
        "no start is recorded for the excluded target"
    );
    assert_eq!(mob.calls(&outside_session), before_outside);
    mob.handle.shutdown().await.expect("shutdown");
}

/// The attach is a host start: its pass asks the start entry about each
/// eligible binding. A goal the host made while no pursuit was attached
/// owes its member the first turn, and the attach starts that one turn; a
/// goal that was made and then written before the attach owes one turn for
/// both, and the attach starts that one. Attaching again starts no second
/// turn for either.
#[tokio::test]
async fn attaching_starts_the_one_turn_each_goal_made_before_it_owes() {
    let pursued = Pursued::new("pursuit-attach", false).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let (written, written_session) = pursued.mob.spawn("written").await;
    let base = pursued.mob.calls(&session);
    let written_base = pursued.mob.calls(&written_session);
    let goal = pursued
        .mob
        .goal("bound before the attach", pursued.mob.owner_target(&member))
        .await;
    let written_goal = pursued
        .mob
        .goal(
            "bound and written before the attach",
            pursued.mob.owner_target(&written),
        )
        .await;
    pursued
        .mob
        .revise(&written_goal.item.id, "revised before the attach")
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        (
            pursued.mob.calls(&session),
            pursued.mob.calls(&written_session)
        ),
        (base, written_base),
        "with no pursuit attached nothing is asked and no turn starts"
    );

    pursued.attach();
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued
        .mob
        .wait_calls(&written_session, written_base + 1)
        .await;
    // What the attach's pass kept: the host opted in, and each goal's
    // start was recorded and handed over, the first of its binding.
    let pass = complete_pass(&pursued, None).await;
    assert!(pass.turn_starts_enabled, "the host opted in");
    let answered = |goal: &meerkat::GoalCreateResult| {
        pass.bindings
            .iter()
            .find(|asked| asked.binding_id == goal.attention.binding_id)
            .map(|asked| asked.decision.clone())
    };
    assert_eq!(
        answered(&goal),
        Some(meerkat::AttentionStartPassDecision::HandedOver { starts: 1 })
    );
    assert_eq!(
        answered(&written_goal),
        Some(meerkat::AttentionStartPassDecision::HandedOver { starts: 1 })
    );
    assert_eq!(
        (
            pass.counts().handed_over,
            pass.counts().hand_over_refused,
            pass.counts().hand_over_failed
        ),
        (2, 0, 0)
    );
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&session),
            pursued.mob.calls(&written_session)
        ),
        (base + 1, written_base + 1),
        "the attach starts the one turn each goal owes: one for a creation, one for a \
         creation and the write after it"
    );
    assert_eq!(
        pursued.mob.last_projection(&written_session),
        Some(pursued.mob.projection(&written_goal).await),
        "the written goal's turn runs under the binding's current projection"
    );

    pursued.no_start_outstanding().await;
    pursued.attach();
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&session),
            pursued.mob.calls(&written_session)
        ),
        (base + 1, written_base + 1),
        "attaching again starts no second turn"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A binding the host's predicate says no to is not pursued: a write of its
/// item starts no turn of its member, while a pursued binding's member
/// takes its turn.
#[tokio::test]
async fn a_binding_the_host_does_not_state_is_not_pursued() {
    let pursued = Pursued::new("pursuit-not-stated", true).await;
    let (stated, stated_session) = pursued.mob.spawn("stated").await;
    let (unstated, unstated_session) = pursued.mob.spawn("unstated").await;
    let unstated_target = pursued.mob.owner_target(&unstated);
    pursued.do_not_pursue(&unstated_target);
    let stated_base = pursued.mob.calls(&stated_session);
    let unstated_base = pursued.mob.calls(&unstated_session);

    let unstated_goal = pursued.mob.goal("not stated", unstated_target).await;
    pursued
        .mob
        .revise(&unstated_goal.item.id, "revised by the host")
        .await;
    pursued
        .mob
        .goal("stated", pursued.mob.owner_target(&stated))
        .await;
    pursued
        .mob
        .wait_calls(&stated_session, stated_base + 1)
        .await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&unstated_session),
        unstated_base,
        "a binding that is not stated starts no turn"
    );
    assert_eq!(pursued.mob.calls(&stated_session), stated_base + 1);
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// Two members pursue one item. A write of the item by one of them, through
/// a WorkGraph service that carries its key, starts no turn of the writer
/// and exactly one of the other: the store moves the writer's own record
/// with the write and owes the other pursuer a turn. A write by a member
/// that does not pursue the item starts a turn of both, and so does the
/// host's.
#[tokio::test]
async fn a_pursuers_write_starts_no_turn_of_its_own_and_exactly_one_of_the_other_pursuer() {
    let pursued = Pursued::new("pursuit-own-write", true).await;
    let (writer, writer_session) = pursued.mob.spawn("writer").await;
    let (other, other_session) = pursued.mob.spawn("other").await;
    let (outsider, _outsider_session) = pursued.mob.spawn("outsider").await;
    // Bound in the coordinate mode: the row is about who writes the item,
    // and a creation in that mode owes nothing.
    let goal = pursued
        .mob
        .goal_in_mode(
            "work of two members",
            pursued.mob.owner_target(&writer),
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
    let bound: meerkat::GoalBindExistingRequest = serde_json::from_value(serde_json::json!({
        "item_id": goal.item.id,
        "expected_item_revision": goal.item.revision,
        "target": pursued.mob.owner_target(&other),
        "mode": "coordinate",
    }))
    .expect("a bind request");
    pursued
        .mob
        .workgraph
        .bind_goal_attention(bound)
        .await
        .expect("the host binds the other member to the item");
    pursued.settled().await;
    let writer_base = pursued.mob.calls(&writer_session);
    let other_base = pursued.mob.calls(&other_session);

    // The service each member's own WorkGraph tools write through.
    let own_service =
        |member: &AgentIdentity| {
            pursued.mob.workgraph.clone().with_commit_origin(
                meerkat::WorkGraphCommitOrigin::Member(
                    crate::lower_agent_identity_owner_key(pursued.mob.handle.mob_id(), member)
                        .expect("the member's key"),
                ),
            )
        };
    pursued
        .mob
        .revise_through(
            &own_service(&writer),
            &goal.item.id,
            "revised by the writer",
        )
        .await;
    pursued.mob.wait_calls(&other_session, other_base + 1).await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&writer_session),
            pursued.mob.calls(&other_session)
        ),
        (writer_base, other_base + 1),
        "a pursuer's write starts no turn of its own and exactly one of the other pursuer"
    );
    // The writer's own record moved with its write, inside the write: it
    // stands at the item's revision with no start, so nothing is owed for
    // that write at a later host start either.
    let written = pursued
        .mob
        .workgraph
        .get(None, None, goal.item.id.clone())
        .await
        .expect("read the item");
    let moved = weighing_row(&pursued, &goal).await;
    assert_eq!(
        (moved.1, moved.2),
        (0, written.revision),
        "the writer's record stands at the item's revision with no start: {moved:?}"
    );

    pursued
        .mob
        .revise_through(
            &own_service(&outsider),
            &goal.item.id,
            "revised by a member that does not pursue the item",
        )
        .await;
    pursued
        .mob
        .wait_calls(&writer_session, writer_base + 1)
        .await;
    pursued.mob.wait_calls(&other_session, other_base + 2).await;
    pursued.settled().await;
    pursued
        .mob
        .revise(&goal.item.id, "revised by the host")
        .await;
    pursued
        .mob
        .wait_calls(&writer_session, writer_base + 2)
        .await;
    pursued.mob.wait_calls(&other_session, other_base + 3).await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&writer_session),
            pursued.mob.calls(&other_session)
        ),
        (writer_base + 2, other_base + 3),
        "a write by a member that does not pursue the item, and the host's, each start \
         one turn of each pursuer"
    );

    // A paused binding is still its member's own: while the writer's
    // binding is paused, the writer's write of the item starts no turn of
    // the writer and one of the other pursuer.
    let writers_binding = pursued
        .mob
        .workgraph
        .attention_binding(meerkat::AttentionBindingRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("read the writer's binding")
        .attention;
    pursued
        .mob
        .workgraph
        .pause_attention(meerkat::AttentionPauseRequest {
            binding_id: writers_binding.binding_id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: writers_binding.machine_state.revision,
            until: None,
        })
        .await
        .expect("the host pauses the writer's binding");
    pursued.settled().await;
    pursued
        .mob
        .revise_through(
            &own_service(&writer),
            &goal.item.id,
            "revised by the writer while its binding is paused",
        )
        .await;
    pursued.mob.wait_calls(&other_session, other_base + 4).await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&writer_session),
            pursued.mob.calls(&other_session)
        ),
        (writer_base + 2, other_base + 4),
        "a paused binding of the writer is still its own: no turn of the writer, one of \
         the other pursuer"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// TWO PURSUERS THAT WRITE IN TURN, AND WHERE IT ENDS. Two members pursue
/// one item. The first writes it: the second takes one turn. The second
/// writes it in answer: the first takes one turn. That turn writes
/// nothing, and there the exchange ends: no further turn of either starts.
/// Each write gave the other pursuer exactly one turn and its writer none.
#[tokio::test]
async fn two_pursuers_owe_each_other_a_turn_per_write_until_a_turn_writes_nothing() {
    let pursued = Pursued::new("pursuit-exchange-ends", true).await;
    let (first, first_session) = pursued.mob.spawn("first").await;
    let (second, second_session) = pursued.mob.spawn("second").await;
    let goal = pursued
        .mob
        .goal_in_mode(
            "work of two members",
            pursued.mob.owner_target(&first),
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
    let bound: meerkat::GoalBindExistingRequest = serde_json::from_value(serde_json::json!({
        "item_id": goal.item.id,
        "expected_item_revision": goal.item.revision,
        "target": pursued.mob.owner_target(&second),
        "mode": "coordinate",
    }))
    .expect("a bind request");
    pursued
        .mob
        .workgraph
        .bind_goal_attention(bound)
        .await
        .expect("the host binds the second member to the item");
    pursued.settled().await;
    let first_base = pursued.mob.calls(&first_session);
    let second_base = pursued.mob.calls(&second_session);
    let own_service =
        |member: &AgentIdentity| {
            pursued.mob.workgraph.clone().with_commit_origin(
                meerkat::WorkGraphCommitOrigin::Member(
                    crate::lower_agent_identity_owner_key(pursued.mob.handle.mob_id(), member)
                        .expect("the member's key"),
                ),
            )
        };

    pursued
        .mob
        .revise_through(&own_service(&first), &goal.item.id, "written by the first")
        .await;
    pursued
        .mob
        .wait_calls(&second_session, second_base + 1)
        .await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&first_session),
            pursued.mob.calls(&second_session)
        ),
        (first_base, second_base + 1),
        "the first's write gives the second one turn and the first none"
    );

    pursued
        .mob
        .revise_through(
            &own_service(&second),
            &goal.item.id,
            "written by the second in answer",
        )
        .await;
    pursued.mob.wait_calls(&first_session, first_base + 1).await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&first_session),
            pursued.mob.calls(&second_session)
        ),
        (first_base + 1, second_base + 1),
        "the second's write gives the first one turn and the second none"
    );

    // The first's turn wrote nothing. Nothing is owed to anybody now.
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&first_session),
            pursued.mob.calls(&second_session)
        ),
        (first_base + 1, second_base + 1),
        "the exchange ends at the turn that writes nothing: no further turn of either"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A PURSUER THAT WAS PAUSED WHILE ANOTHER WROTE IS OWED ITS TURN AFTER THE
/// RESUME. Two members pursue one item. The host pauses the second's
/// binding, and the first writes the item. Nothing starts: the write is the
/// first's own, and a paused binding takes no turn. The second's record is
/// not moved by another's write, so when the host resumes its binding the
/// second takes exactly one turn, and the first none.
#[tokio::test]
async fn a_write_while_another_pursuer_is_paused_owes_it_one_turn_after_its_resume() {
    let pursued = Pursued::new("pursuit-paused-other", true).await;
    let (first, first_session) = pursued.mob.spawn("first").await;
    let (second, second_session) = pursued.mob.spawn("second").await;
    let goal = pursued
        .mob
        .goal_in_mode(
            "work of two members",
            pursued.mob.owner_target(&first),
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
    let bound: meerkat::GoalBindExistingRequest = serde_json::from_value(serde_json::json!({
        "item_id": goal.item.id,
        "expected_item_revision": goal.item.revision,
        "target": pursued.mob.owner_target(&second),
        "mode": "coordinate",
    }))
    .expect("a bind request");
    let seconds_binding = pursued
        .mob
        .workgraph
        .bind_goal_attention(bound)
        .await
        .expect("the host binds the second member to the item")
        .attention
        .binding_id;
    pursued.settled().await;
    let read_seconds_binding = || async {
        pursued
            .mob
            .workgraph
            .attention_binding(meerkat::AttentionBindingRequest {
                binding_id: seconds_binding.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("read the second's binding")
            .attention
    };
    let binding = read_seconds_binding().await;
    pursued
        .mob
        .workgraph
        .pause_attention(meerkat::AttentionPauseRequest {
            binding_id: binding.binding_id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: binding.machine_state.revision,
            until: None,
        })
        .await
        .expect("the host pauses the second's binding");
    pursued.settled().await;
    let first_base = pursued.mob.calls(&first_session);
    let second_base = pursued.mob.calls(&second_session);

    let firsts_service =
        pursued
            .mob
            .workgraph
            .clone()
            .with_commit_origin(meerkat::WorkGraphCommitOrigin::Member(
                crate::lower_agent_identity_owner_key(pursued.mob.handle.mob_id(), &first)
                    .expect("the first's key"),
            ));
    pursued
        .mob
        .revise_through(
            &firsts_service,
            &goal.item.id,
            "written by the first while the second is paused",
        )
        .await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&first_session),
            pursued.mob.calls(&second_session)
        ),
        (first_base, second_base),
        "while the second is paused the first's write starts no turn of either"
    );

    let binding = read_seconds_binding().await;
    pursued
        .mob
        .workgraph
        .resume_attention(meerkat::AttentionResumeRequest {
            binding_id: binding.binding_id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: binding.machine_state.revision,
        })
        .await
        .expect("the host resumes the second's binding");
    pursued
        .mob
        .wait_calls(&second_session, second_base + 1)
        .await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&first_session),
            pursued.mob.calls(&second_session)
        ),
        (first_base, second_base + 1),
        "after its resume the second takes exactly one turn for the write it was paused \
         through, and the first none"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A binding onto a member's session is pursued like one onto its name.
#[tokio::test]
async fn a_binding_onto_a_members_session_is_pursued() {
    let pursued = Pursued::new("pursuit-session-target", true).await;
    let (_member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);

    let goal = pursued
        .mob
        .goal(
            "bound to the member's session",
            meerkat::GoalAttentionTarget::Session {
                session_id: session.clone(),
            },
        )
        .await;
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.settled().await;
    assert_eq!(pursued.mob.calls(&session), base + 1);
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await)
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// The pursuit is started by a committed write that is told to it and by
/// nothing else: its source is a commit observer, and it names no timer, no
/// interval and no sleep.
#[test]
fn the_pursuit_is_told_of_writes_and_keeps_no_clock() {
    let source = include_str!("../workgraph_pursuit.rs");
    assert!(
        source.contains("impl meerkat::WorkGraphCommitObserver for"),
        "the pursuit is told of committed writes by the service that made them"
    );
    for clock in ["tokio::time", "interval", "sleep", "Instant", "timeout"] {
        assert!(
            !source.contains(clock),
            "the pursuit's source names `{clock}`"
        );
    }
}

/// The mob's realm of a host's WorkGraph tells the host's observer: a
/// write through it is told once, attributed to nobody.
#[tokio::test]
async fn the_mobs_realm_of_a_hosts_workgraph_tells_the_hosts_observer() {
    let recorded = Arc::new(RecordedNotices::default());
    let host = meerkat::WorkGraphService::with_scope(
        Arc::new(meerkat::MemoryWorkGraphStore::new()),
        "pursuit-carry-realm",
        meerkat::WorkNamespace::new("goals").expect("namespace"),
    )
    .with_commit_observer(recorded.clone());
    let mob_id = MobId::from("pursuit-carry-mob");
    let mob_realm = crate::mob_scoped_workgraph_service(&host, &mob_id)
        .expect("mob realm")
        .expect("the mob's WorkGraph service");

    let item = mob_realm
        .create(meerkat::CreateWorkItemRequest {
            title: "an item of the mob's realm".to_string(),
            ..Default::default()
        })
        .await
        .expect("create the item");
    let told = recorded.taken();
    assert_eq!(told.len(), 1, "the write is told once: {told:?}");
    assert_eq!(
        (
            told[0].realm_id(),
            told[0].namespace(),
            told[0].item_id(),
            told[0].binding_id(),
            told[0].item_revision(),
            told[0].origin(),
        ),
        (
            item.realm_id.as_str(),
            &item.namespace,
            &item.id,
            None,
            Some(item.revision),
            &meerkat::WorkGraphCommitOrigin::Unattributed,
        )
    );
    assert_ne!(
        item.realm_id,
        host.default_realm_id(),
        "the item is in the mob's realm, not the host's"
    );
}

/// A write a member makes through the WorkGraph tools its build was given
/// is told with that member's key as its origin.
#[tokio::test]
async fn a_members_workgraph_tools_tell_the_member_as_the_origin() {
    let recorded = Arc::new(RecordedNotices::default());
    let host = meerkat::WorkGraphService::with_scope(
        Arc::new(meerkat::MemoryWorkGraphStore::new()),
        "pursuit-origin-realm",
        meerkat::WorkNamespace::new("goals").expect("namespace"),
    )
    .with_commit_observer(recorded.clone());
    let mob = ProbeMob::new("pursuit-origin", &host).await;
    let (member, _session) = mob.spawn("writer").await;
    let tools = mob
        .kept_tools
        .lock()
        .expect("kept tools")
        .last()
        .cloned()
        .expect("the member's build was given WorkGraph tools");
    recorded.taken();

    let args =
        RawValue::from_string(serde_json::json!({ "title": "made by the member" }).to_string())
            .expect("raw workgraph_create args");
    tools
        .dispatch(ToolCallView {
            id: "member-create",
            name: "workgraph_create",
            args: &args,
        })
        .await
        .expect("the member creates an item with its own tools");

    let told = recorded.taken();
    assert_eq!(told.len(), 1, "one item was written: {told:?}");
    assert_eq!(
        told[0].origin(),
        &meerkat::WorkGraphCommitOrigin::Member(
            crate::lower_agent_identity_owner_key(mob.handle.mob_id(), &member)
                .expect("the member's key")
        ),
        "the write is attributed to the member whose tools made it"
    );
    mob.handle.shutdown().await.expect("shutdown");
}

/// THE WRITER IS THE MEMBER OF THE SESSION THAT MADE THE CALL, WHATEVER THE
/// CALL'S ARGUMENTS NAME. A member that pursues nothing claims an item
/// through its own WorkGraph tools, and its arguments name the item's
/// pursuer as the claim's owner. The claim is made in the pursuer's key, as
/// asked. The write is still the caller's: the pursuer's record does not
/// move with it, and the pursuer takes exactly one turn for it. Had the
/// store read the writer from the arguments, the write would have been the
/// pursuer's own and no turn would have started.
#[tokio::test]
async fn a_tool_call_whose_arguments_name_another_member_is_still_its_callers_write() {
    let pursued = Pursued::new("pursuit-named-in-arguments", true).await;
    let (pursuer, pursuer_session) = pursued.mob.spawn("pursuer").await;
    let goal = pursued
        .mob
        .goal(
            "work the pursuer pursues",
            pursued.mob.owner_target(&pursuer),
        )
        .await;
    pursued.mob.wait_calls(&pursuer_session, 1).await;
    pursued.settled().await;
    let base = pursued.mob.calls(&pursuer_session);
    let (_caller, _caller_session) = pursued.mob.spawn("caller").await;
    let tools = pursued
        .mob
        .kept_tools
        .lock()
        .expect("kept tools")
        .last()
        .cloned()
        .expect("the caller's build was given WorkGraph tools");
    let item = pursued
        .mob
        .workgraph
        .get(None, None, goal.item.id.clone())
        .await
        .expect("read the item");
    let pursuers_key = crate::lower_agent_identity_owner_key(pursued.mob.handle.mob_id(), &pursuer)
        .expect("the pursuer's key");

    let args = RawValue::from_string(
        serde_json::json!({
            "id": item.id,
            "expected_revision": item.revision,
            "owner": { "key": pursuers_key },
            "lease_seconds": 60,
        })
        .to_string(),
    )
    .expect("raw workgraph_claim args");
    tools
        .dispatch(ToolCallView {
            id: "caller-claim",
            name: "workgraph_claim",
            args: &args,
        })
        .await
        .expect("the caller claims the item in the pursuer's name with its own tools");

    pursued.mob.wait_calls(&pursuer_session, base + 1).await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&pursuer_session),
        base + 1,
        "the claim is another member's write: the pursuer takes exactly one turn for it"
    );
    let claimed = pursued
        .mob
        .workgraph
        .get(None, None, goal.item.id.clone())
        .await
        .expect("read the item");
    assert_eq!(
        claimed.claim.as_ref().map(|claim| &claim.owner.key),
        Some(&pursuers_key),
        "the claim is in the key the arguments named"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A member whose own binding on an item the host does not state is not a
/// pursuer of the item: its write of the item, through a WorkGraph service
/// that carries its key, starts one turn of the member whose binding the
/// host states, and none of its own.
#[tokio::test]
async fn a_write_by_a_member_whose_own_binding_is_not_stated_starts_the_stated_pursuers_turn() {
    let pursued = Pursued::new("pursuit-unstated-writer", true).await;
    let (coordinator, coordinator_session) = pursued.mob.spawn("coordinator").await;
    let (worker, worker_session) = pursued.mob.spawn("worker").await;
    // The host states the coordinator's binding only.
    let worker_target = pursued.mob.owner_target(&worker);
    pursued.do_not_pursue(&worker_target);
    // Bound in the coordinate mode: the row is about who writes the item,
    // and a creation in that mode owes nothing.
    let goal = pursued
        .mob
        .goal_in_mode(
            "work of a coordinator and a worker",
            pursued.mob.owner_target(&coordinator),
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
    let bound: meerkat::GoalBindExistingRequest = serde_json::from_value(serde_json::json!({
        "item_id": goal.item.id,
        "expected_item_revision": goal.item.revision,
        "target": worker_target,
        "mode": "coordinate",
    }))
    .expect("a bind request");
    pursued
        .mob
        .workgraph
        .bind_goal_attention(bound)
        .await
        .expect("the host binds the worker to the item");
    pursued.settled().await;
    let coordinator_base = pursued.mob.calls(&coordinator_session);
    let worker_base = pursued.mob.calls(&worker_session);
    let (_, starts_before, _) = weighing_row(&pursued, &goal).await;

    // The service the worker's own WorkGraph tools write through.
    let workers_own =
        pursued
            .mob
            .workgraph
            .clone()
            .with_commit_origin(meerkat::WorkGraphCommitOrigin::Member(
                crate::lower_agent_identity_owner_key(pursued.mob.handle.mob_id(), &worker)
                    .expect("the worker's key"),
            ));
    pursued
        .mob
        .revise_through(&workers_own, &goal.item.id, "revised by the worker")
        .await;
    pursued
        .mob
        .wait_calls(&coordinator_session, coordinator_base + 1)
        .await;
    pursued.settled().await;
    assert_eq!(
        (
            pursued.mob.calls(&coordinator_session),
            pursued.mob.calls(&worker_session)
        ),
        (coordinator_base + 1, worker_base),
        "the write of a member whose own binding is not stated starts one turn of the \
         stated pursuer and none of its own"
    );
    // The write is not a pursuer's own: it is marked and asked about, so
    // the stated pursuer's record counts the start. A write told as the
    // pursuer's own would have moved the record and counted none.
    let (_, starts_after, _) = weighing_row(&pursued, &goal).await;
    assert_eq!(
        starts_after,
        starts_before + 1,
        "the write of another than the pursuer is asked about, not told as the pursuer's own"
    );
    assert_eq!(
        pursued.mob.last_projection(&coordinator_session),
        Some(pursued.mob.projection(&goal).await),
        "the coordinator's turn runs under the projection of the item as the worker left it"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// What the host reads of an item when it asks whether a write changed its
/// eligibility or its claim: its status, its claim, and whether the realm's
/// ready list holds it.
async fn eligibility_and_claim(
    service: &meerkat::WorkGraphService,
    item: &meerkat::WorkItemId,
) -> (meerkat::WorkStatus, Option<meerkat::WorkClaim>, bool) {
    let read = service
        .get(None, None, item.clone())
        .await
        .expect("read the item");
    let ready = service
        .ready(meerkat::ReadyWorkFilter::default())
        .await
        .expect("the ready list")
        .iter()
        .any(|listed| &listed.id == item);
    (read.status, read.claim, ready)
}

/// A finish-by target written on `item` through `service`: `operation` is
/// the update's tagged set or clear. Answers the item as written, with its
/// targets.
async fn write_finish_by(
    service: &meerkat::WorkGraphService,
    item: &meerkat::WorkItemId,
    operation: serde_json::Value,
) -> meerkat::WorkItemView {
    let current = service
        .get(None, None, item.clone())
        .await
        .expect("read the item");
    let update: meerkat::UpdateWorkItemRequest = serde_json::from_value(serde_json::json!({
        "id": item,
        "expected_revision": current.revision,
    }))
    .expect("an update that names the item and its revision");
    let target: meerkat::WorkFinishByUpdate =
        serde_json::from_value(operation).expect("a finish-by set or clear");
    service
        .update_with_targets(
            update,
            meerkat::WorkItemTargetsUpdate::with_finish_by(target),
        )
        .await
        .expect("write the target")
}

/// The host sets on `item` a target a few seconds ahead and waits past it.
/// The set is an item write: it starts `set_starts` turns of the member on
/// `session` (one where the entry owes a turn for it, none beside another
/// owner's claim), which took `turns_before` turns so far. The target's
/// passing starts none, and the item's status, its claim and its place in
/// the ready list are after the passing what they were after the set.
/// Answers them.
async fn a_target_that_passes(
    pursued: &Pursued,
    item: &meerkat::WorkItemId,
    session: &SessionId,
    turns_before: usize,
    set_starts: usize,
) -> (meerkat::WorkStatus, Option<meerkat::WorkClaim>, bool) {
    let target =
        chrono::DateTime::<chrono::Utc>::from_timestamp(chrono::Utc::now().timestamp() + 3, 0)
            .expect("a time a few seconds ahead");
    let written = write_finish_by(
        &pursued.mob.workgraph,
        item,
        serde_json::json!({
            "op": "set",
            "value": target.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        }),
    )
    .await;
    assert_eq!(
        written.targets.finish_by,
        Some(target),
        "the update committed the near target"
    );
    pursued
        .mob
        .wait_calls(session, turns_before + set_starts)
        .await;
    pursued.settled().await;
    let as_set = eligibility_and_claim(&pursued.mob.workgraph, item).await;

    while chrono::Utc::now() < target + chrono::Duration::milliseconds(500) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(session),
        turns_before + set_starts,
        "the set of a near target starts what the entry owes for it, and the target's passing \
         starts nothing"
    );
    assert_eq!(
        eligibility_and_claim(&pursued.mob.workgraph, item).await,
        as_set,
        "the target's passing changes neither the item's status, nor its claim, nor its place \
         in the ready list"
    );
    as_set
}

/// A finish-by target is item data that gates nothing, and writing it is an
/// item write like any other. With pursuit attached, the host sets a target
/// far in the future on a bound item: the committed update starts one turn
/// of the pursuing member, under the projection of the item as written, and
/// nothing waits for the target's time. The item's status, its claim and
/// its place in the ready list are what they were. A target a few seconds
/// ahead is then set and passes: the set starts one turn, the passing
/// none, and the item stays ready and unclaimed. Another owner then claims
/// the item. Beside that claim the ledger starts no turn: not for the
/// claim, not for a second near target that is set and passes on the
/// claimed item, and not for the clear of the target; the claim is the
/// claimant's throughout. When the claimant releases the item the member
/// takes one turn, for all that was written meanwhile. In a mob whose
/// pursuit is not attached the same set starts no turn; attaching
/// afterwards starts the one turn that write owes.
#[tokio::test]
async fn a_finish_by_set_or_clear_on_a_pursued_item_starts_one_turn_and_gates_nothing() {
    const FAR: &str = "2099-01-01T00:00:00Z";
    let pursued = Pursued::new("pursuit-finish-by", true).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    let item = goal.item.id.clone();
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 1,
        "the goal's creation starts one turn"
    );
    let before = eligibility_and_claim(&pursued.mob.workgraph, &item).await;
    assert!(
        before.1.is_none() && before.2,
        "before the target is set the item is ready and not claimed: {before:?}"
    );

    // The set of a target far in the future.
    let written = write_finish_by(
        &pursued.mob.workgraph,
        &item,
        serde_json::json!({ "op": "set", "value": FAR }),
    )
    .await;
    assert_eq!(
        written.targets.finish_by,
        Some(FAR.parse().expect("the target")),
        "the update committed the target"
    );
    pursued.mob.wait_calls(&session, base + 2).await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 2,
        "the committed set starts one turn, and no time that passes starts another"
    );
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await),
        "the turn runs under the projection of the item as written"
    );
    assert_eq!(
        eligibility_and_claim(&pursued.mob.workgraph, &item).await,
        before,
        "the set changes neither the item's status, nor its claim, nor its place in the ready list"
    );

    // A target that passes while the item is ready and unclaimed.
    let passed_unclaimed = a_target_that_passes(&pursued, &item, &session, base + 2, 1).await;
    assert_eq!(
        passed_unclaimed, before,
        "after a target passed the item is ready and unclaimed as before"
    );

    // Another owner claims the item, whose target is in the past now.
    let current = pursued
        .mob
        .workgraph
        .get(None, None, item.clone())
        .await
        .expect("read the item");
    let claimed = pursued
        .mob
        .workgraph
        .claim(meerkat::ClaimWorkItemRequest {
            id: item.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: current.revision,
            owner: meerkat::WorkOwner::new(
                meerkat::WorkOwnerKey::agent("claimant").expect("the claimant's key"),
            ),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .expect("the item whose target passed is claimed now");
    assert!(
        claimed.claim.is_some(),
        "the claim is the claimant's: {claimed:?}"
    );
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 3,
        "beside another owner's claim no turn starts: not for the claim itself"
    );
    let claimed_before = eligibility_and_claim(&pursued.mob.workgraph, &item).await;
    assert_eq!(
        claimed_before.1, claimed.claim,
        "the store holds the claim as it was made"
    );

    // A target that passes while the item is claimed by another owner.
    let passed_claimed = a_target_that_passes(&pursued, &item, &session, base + 3, 0).await;
    assert_eq!(
        passed_claimed, claimed_before,
        "after a target passed the claim is the claimant's as before"
    );

    // The clear.
    let cleared = write_finish_by(
        &pursued.mob.workgraph,
        &item,
        serde_json::json!({ "op": "clear" }),
    )
    .await;
    assert_eq!(
        cleared.targets.finish_by, None,
        "the update cleared the target"
    );
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 3,
        "beside another owner's claim the committed clear starts no turn"
    );
    assert_eq!(
        eligibility_and_claim(&pursued.mob.workgraph, &item).await,
        claimed_before,
        "the clear changes neither the item's status, nor whose claim it is, nor its place in \
         the ready list"
    );

    // The claimant releases the item: the member takes one turn for all
    // that was written beside the claim.
    pursued
        .mob
        .workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: item.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: cleared.item.revision,
        })
        .await
        .expect("the claimant's claim is released");
    pursued.mob.wait_calls(&session, base + 4).await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 4,
        "the release starts one turn, and no more, for the writes made beside the claim"
    );
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await),
        "that turn runs under the projection of the item as it stands"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");

    // The same set with no pursuit attached starts no turn; attaching
    // afterwards is a host start, whose pass starts the one turn it owes.
    let unpursued = Pursued::new("pursuit-finish-by-control", false).await;
    let (member, session) = unpursued.mob.spawn("owner").await;
    let base = unpursued.mob.calls(&session);
    let goal = unpursued
        .mob
        .goal("work for the owner", unpursued.mob.owner_target(&member))
        .await;
    let written = write_finish_by(
        &unpursued.mob.workgraph,
        &goal.item.id,
        serde_json::json!({ "op": "set", "value": FAR }),
    )
    .await;
    assert_eq!(
        written.targets.finish_by,
        Some(FAR.parse().expect("the target")),
        "the update committed the target with no pursuit attached"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        unpursued.mob.calls(&session),
        base,
        "with no pursuit attached the set starts no turn"
    );
    unpursued.attach();
    unpursued.mob.wait_calls(&session, base + 1).await;
    unpursued.settled().await;
    unpursued.settled().await;
    assert_eq!(
        unpursued.mob.calls(&session),
        base + 1,
        "attaching afterwards starts the one turn the set owes, and no more"
    );
    unpursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A pursuit opened for a mob's realm and not yet bound to the mob keeps
/// the writes it is told and starts no turn. Bound to the mob, it makes its
/// start-time pass, which starts the one turn the store owes for a goal
/// that was created and revised meanwhile, under the projection the store
/// holds at the bind; the writes that waited are then weighed and find
/// that start outstanding, so they start nothing more. The same write told
/// once more starts no second turn, whether it is told to the bound
/// pursuit or waits in a pursuit that is opened again and bound later.
#[tokio::test]
async fn writes_told_to_an_opened_pursuit_wait_and_start_one_turn_once_it_is_bound() {
    let pursued = Pursued::new("pursuit-opened-bound", false).await;
    let opened = pursued
        .pursuit
        .open(pursued.mob.handle.mob_id())
        .expect("open the pursuit");
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);
    let sentinel_base = pursued.mob.calls(&pursued.sentinel_session);
    let goal = pursued
        .mob
        .goal(
            "bound while the pursuit waits",
            pursued.mob.owner_target(&member),
        )
        .await;
    pursued
        .mob
        .revise(&goal.item.id, "revised while the pursuit waits")
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        pursued.mob.calls(&session),
        base,
        "an opened pursuit that is not bound starts no turn for a write it is told"
    );
    assert_eq!(
        pursued.mob.calls(&pursued.sentinel_session),
        sentinel_base,
        "an opened pursuit that is not bound starts no turn of any member"
    );

    opened
        .bind(&pursued.mob.handle)
        .expect("bind the opened pursuit");
    pursued.not_pursued.lock().expect("not pursued").clear();
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 1,
        "the writes that waited start one turn once the pursuit is bound"
    );
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await),
        "the turn runs under the projection the store holds at the bind"
    );

    // Told once more to the bound pursuit: the record already holds that
    // write.
    pursued.tell_again(&goal.item);
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 1,
        "a write told again to the bound pursuit starts no second turn"
    );

    // Told once more while a pursuit opened again waits, and bound later:
    // a notice that is weighed late finds the same record.
    pursued.no_start_outstanding().await;
    let opened_again = pursued
        .pursuit
        .open(pursued.mob.handle.mob_id())
        .expect("open the pursuit again");
    pursued.tell_again(&goal.item);
    opened_again
        .bind(&pursued.mob.handle)
        .expect("bind the pursuit opened again");
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 1,
        "a notice that waited for a write the member already took a turn for starts no \
         second turn"
    );

    // The pursuit bound last pursues: the next revision starts the next turn.
    pursued
        .mob
        .revise(&goal.item.id, "revised after the second bind")
        .await;
    pursued.mob.wait_calls(&session, base + 2).await;
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// An opened pursuit that is dropped unbound listens no more and leaves
/// nothing behind: the notices it was told are gone with it. A pursuit
/// attached later makes its own start-time pass and pursues from its own
/// attach on: its pass starts the one turn a goal made meanwhile owes, and
/// a notice that the dropped pursuit was told is weighed by nobody. A
/// pursuit opened for one mob is not bound to another.
#[tokio::test]
async fn an_opened_pursuit_dropped_unbound_leaves_nothing_for_a_later_one() {
    let pursued = Pursued::new("pursuit-opened-dropped", false).await;
    let other = Pursued::new("pursuit-opened-other", false).await;
    let opened = pursued
        .pursuit
        .open(pursued.mob.handle.mob_id())
        .expect("open the pursuit");
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal(
            "bound while the pursuit waits",
            pursued.mob.owner_target(&member),
        )
        .await;

    // Refused for another mob: the refusal drops the opened pursuit.
    let refused = opened.bind(&other.mob.handle);
    assert!(
        matches!(refused, Err(MobError::WiringError(_))),
        "a pursuit opened for one mob must not be bound to another: {refused:?}"
    );

    pursued.attach();
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 1,
        "the later attach's pass starts the one turn the goal owes, and what the dropped \
         pursuit was told starts nothing beside it"
    );
    pursued
        .mob
        .revise(&goal.item.id, "revised after the attach")
        .await;
    pursued.mob.wait_calls(&session, base + 2).await;
    pursued.mob.handle.shutdown().await.expect("shutdown");
    other.mob.handle.shutdown().await.expect("shutdown");
}

/// A weighing that dies does not end the pursuit. The host's predicate
/// panics when it is asked about one binding, so the weighing of a write to
/// that binding's item dies. The next write to another member's pursued
/// item still starts that member's turn; the member whose binding the
/// predicate died for takes none.
#[tokio::test]
async fn a_weighing_that_dies_does_not_swallow_the_next_writes_turn() {
    let pursued = Pursued::new("pursuit-weighing-dies", true).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let (doomed, doomed_session) = pursued.mob.spawn("doomed").await;
    let base = pursued.mob.calls(&session);
    let doomed_base = pursued.mob.calls(&doomed_session);
    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.settled().await;

    // The goal's creation is told for its item and for its binding: the
    // predicate dies in the weighing of each.
    let doomed_target = pursued.mob.owner_target(&doomed);
    pursued.die_for(&doomed_target);
    pursued
        .mob
        .goal("work whose weighing dies", doomed_target)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    pursued
        .mob
        .revise(&goal.item.id, "revised after a weighing died")
        .await;
    pursued.mob.wait_calls(&session, base + 2).await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 2,
        "the write after a weighing that died starts its one turn"
    );
    assert_eq!(
        pursued.mob.calls(&doomed_session),
        doomed_base,
        "no turn is started for the write whose weighing died"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

// --- the start-time pass ---

/// What the goal status read of the mob's realm shows for `goal`'s
/// binding's start pass.
async fn start_pass_read(
    pursued: &Pursued,
    goal: &meerkat::GoalCreateResult,
) -> meerkat::AttentionStartPass {
    pursued
        .mob
        .workgraph
        .goal_attention_status(meerkat::GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
        .attention_start_pass
        .expect("this service answers the start pass")
}

/// Wait for the mob's newest start-time pass to be complete, under another
/// identity than `after`.
async fn complete_pass(pursued: &Pursued, after: Option<&str>) -> crate::WorkGraphPursuitPass {
    tokio::time::timeout(WAIT, async {
        loop {
            if let Some(pass) = pursued.pursuit.host_start_pass(pursued.mob.handle.mob_id())
                && pass.complete
                && after != Some(pass.pass_id.as_str())
            {
                return pass;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the start-time pass completes")
}

/// THE START-TIME PASS ON A HOST THAT DID NOT OPT IN. Three goals stand in
/// the store before the pursuit is attached: one the host pursues, bound to
/// a member; one the host's predicate says no to; one bound to a key that
/// names no member on the roster. The attach makes one pass. It asks the
/// WorkGraph's start entry about the first binding alone and keeps the
/// entry's answer as it was given: the machine's "opted out", on a store
/// that has no ledger. Nothing is handed over and nothing is written. The
/// goal status read shows the same pass by its identity with that answer
/// for the asked binding, and "not asked" for the other two. A second
/// attach makes a new pass under another identity.
#[tokio::test]
async fn the_start_time_pass_asks_about_each_eligible_binding_once_and_the_read_shows_its_answer() {
    use meerkat::{AttentionStartPass, AttentionStartPassDecision, AttentionStartPassNotRunReason};

    let pursued = Pursued::opted_out("pursuit-start-pass", false).await;
    let mob_id = pursued.mob.handle.mob_id().clone();
    let (member, session) = pursued.mob.spawn("owner").await;
    let (other, other_session) = pursued.mob.spawn("other").await;
    let base = pursued.mob.calls(&session);
    let other_base = pursued.mob.calls(&other_session);

    let asked = pursued
        .mob
        .goal("pursued work", pursued.mob.owner_target(&member))
        .await;
    let other_target = pursued.mob.owner_target(&other);
    pursued.do_not_pursue(&other_target);
    let unstated = pursued
        .mob
        .goal("work the host does not pursue", other_target)
        .await;
    let nobody = pursued
        .mob
        .goal(
            "work bound to nobody here",
            pursued
                .mob
                .owner_target(&AgentIdentity::from("nobody-here")),
        )
        .await;

    // Before any attach: no pass began, and the read says so.
    assert_eq!(pursued.pursuit.host_start_pass(&mob_id), None);
    assert_eq!(
        start_pass_read(&pursued, &asked).await,
        AttentionStartPass::NotRun {
            reason: AttentionStartPassNotRunReason::NoPassBegan
        }
    );

    // The attach, with the host's predicate as the row left it (the
    // sentinel's binding stays not pursued, so the pass has one binding).
    pursued
        .pursuit
        .attach(&pursued.mob.handle)
        .expect("attach the pursuit");
    let pass = complete_pass(&pursued, None).await;
    assert_eq!(pass.mob_id, mob_id);
    assert_eq!(pass.realm_id, pursued.mob.workgraph.default_realm_id());
    assert_eq!(&pass.namespace, pursued.mob.workgraph.default_namespace());
    assert!(!pass.turn_starts_enabled, "the host did not opt in");
    assert!(pass.ended_at.is_some());
    assert_eq!(
        pass.bindings,
        vec![crate::WorkGraphPursuitPassBinding {
            binding_id: asked.attention.binding_id.clone(),
            item_id: asked.item.id.clone(),
            member: member.clone(),
            decision: AttentionStartPassDecision::OptedOut,
        }],
        "one eligible binding, with the entry's answer as it was given"
    );

    // The read shows the same pass and that binding's answer; the two
    // bindings the pass did not ask about read "not asked".
    for (goal, decision) in [
        (&asked, AttentionStartPassDecision::OptedOut),
        (&unstated, AttentionStartPassDecision::NotAsked),
        (&nobody, AttentionStartPassDecision::NotAsked),
    ] {
        match start_pass_read(&pursued, goal).await {
            AttentionStartPass::Complete {
                pass_id,
                started_at,
                ended_at,
                decision: read,
            } => {
                assert_eq!(pass_id, pass.pass_id);
                assert_eq!(started_at, pass.started_at);
                assert_eq!(Some(ended_at), pass.ended_at);
                assert_eq!(read, decision, "{}", goal.item.title);
            }
            other => panic!("expected a complete pass, got {other:?}"),
        }
    }

    // Nothing was handed over and nothing was written.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pursued.mob.calls(&session), base);
    assert_eq!(pursued.mob.calls(&other_session), other_base);
    for goal in [&asked, &unstated, &nobody] {
        let now = pursued
            .mob
            .workgraph
            .goal_status(meerkat::GoalStatusRequest {
                binding_id: goal.attention.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the goal status read");
        assert_eq!(now.item.revision, goal.item.revision);
        assert_eq!(
            now.attention.machine_state.revision,
            goal.attention.machine_state.revision
        );
    }

    // A second attach is a second host start: a new pass, another identity.
    pursued
        .pursuit
        .attach(&pursued.mob.handle)
        .expect("attach the pursuit again");
    let second = complete_pass(&pursued, Some(&pass.pass_id)).await;
    assert_ne!(second.pass_id, pass.pass_id);
    assert_eq!(second.bindings, pass.bindings);
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A HOST THAT DOES NOT ACT FOR A MOB. The host tells the pursuit that it
/// does not act for the mob instead of attaching it. No pass runs: nothing
/// is asked, nothing is kept as a pass, and the goal status read says that
/// no pass ran because the host does not act, which is another answer than
/// "no pass began". A write the host makes afterwards starts no turn.
#[tokio::test]
async fn a_host_that_does_not_act_for_a_mob_makes_no_pass_and_the_read_says_why() {
    use meerkat::{AttentionStartPass, AttentionStartPassNotRunReason};

    let pursued = Pursued::new("pursuit-stand-aside", false).await;
    let mob_id = pursued.mob.handle.mob_id().clone();
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal("pursued work", pursued.mob.owner_target(&member))
        .await;
    assert_eq!(
        start_pass_read(&pursued, &goal).await,
        AttentionStartPass::NotRun {
            reason: AttentionStartPassNotRunReason::NoPassBegan
        }
    );

    pursued
        .pursuit
        .stand_aside_for(&mob_id)
        .expect("the host does not act for the mob");
    assert_eq!(
        start_pass_read(&pursued, &goal).await,
        AttentionStartPass::NotRun {
            reason: AttentionStartPassNotRunReason::HostDoesNotAct
        }
    );
    assert_eq!(pursued.pursuit.host_start_pass(&mob_id), None);

    pursued
        .mob
        .revise(&goal.item.id, "revised on a host that does not act")
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(pursued.mob.calls(&session), base);
    assert_eq!(pursued.pursuit.host_start_pass(&mob_id), None);
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// THE PURSUIT OF A HOST THAT DID NOT OPT IN. The host's one switch is read
/// from the service the pursuit is made over. With it off the pursuit
/// installs no observer, so a committed write is told to nobody, starts no
/// turn and writes nothing more; its attach makes the start-time pass all
/// the same, the entry answers "opted out" for the binding, and the read
/// shows it. A goal that was created and written before the attach is not
/// started either.
#[tokio::test]
async fn the_pursuit_of_a_host_that_did_not_opt_in_weighs_no_write_and_still_makes_its_pass() {
    use meerkat::{AttentionStartPass, AttentionStartPassDecision};

    let pursuit = crate::WorkGraphPursuit::new(
        meerkat::WorkGraphService::with_scope(
            Arc::new(meerkat::MemoryWorkGraphStore::new()),
            "pursuit-pass-only-realm",
            meerkat::WorkNamespace::new("goals").expect("namespace"),
        ),
        Arc::new(|_binding: &meerkat::WorkAttentionBinding| true),
    );
    assert!(!pursuit.weighs_writes());
    assert!(
        pursuit.workgraph_service().commit_observer().is_none(),
        "no observer is installed"
    );
    let mob = ProbeMob::new("pursuit-pass-only", pursuit.workgraph_service()).await;
    let (member, session) = mob.spawn("owner").await;
    let base = mob.calls(&session);
    let goal = mob.goal("pursued work", mob.owner_target(&member)).await;
    mob.revise(&goal.item.id, "revised before the attach").await;

    pursuit.attach(&mob.handle).expect("attach the pursuit");
    let pass = tokio::time::timeout(WAIT, async {
        loop {
            if let Some(pass) = pursuit.host_start_pass(mob.handle.mob_id())
                && pass.complete
            {
                return pass;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the start-time pass completes");
    assert_eq!(pass.bindings.len(), 1);
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::OptedOut
    );
    let read = mob
        .workgraph
        .goal_attention_status(meerkat::GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
        .attention_start_pass;
    assert!(
        matches!(
            &read,
            Some(AttentionStartPass::Complete { pass_id, decision, .. })
                if pass_id == &pass.pass_id && decision == &AttentionStartPassDecision::OptedOut
        ),
        "{read:?}"
    );

    mob.revise(&goal.item.id, "revised on a host that weighs no write")
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        mob.calls(&session),
        base,
        "neither the pass nor a told write starts a turn"
    );
    let now = mob
        .workgraph
        .goal_attention_status(meerkat::GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read");
    assert_eq!(
        now.attention.machine_state.revision, goal.attention.machine_state.revision,
        "nothing was written to the binding"
    );
    assert!(
        !matches!(
            now.attention_weighing,
            Some(meerkat::AttentionWeighingView::Row { .. })
        ),
        "the ledger holds no record of the binding: {:?}",
        now.attention_weighing
    );
    mob.handle.shutdown().await.expect("shutdown");
}

/// A MOB THE HOST FORGETS. While the pursuit is attached, the mob has a
/// pass, which starts the turn a goal made before the attach owes, and a
/// told write starts its member's next turn. Once the host forgets
/// the mob, nothing is kept of it: there is no pass to read, the goal
/// status read says that no pass began, and a committed write of its realm
/// is told to nobody and starts no turn. Attached again, the mob starts
/// anew with a pass of another identity, and that pass starts the one turn
/// the write made meanwhile owes.
#[tokio::test]
async fn a_forgotten_mob_keeps_no_pass_and_its_writes_are_told_to_nobody() {
    use meerkat::{AttentionStartPass, AttentionStartPassNotRunReason};

    let pursued = Pursued::new("pursuit-forget", false).await;
    let mob_id = pursued.mob.handle.mob_id().clone();
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal("pursued work", pursued.mob.owner_target(&member))
        .await;

    pursued.attach();
    let pass = complete_pass(&pursued, None).await;
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.no_start_outstanding().await;
    pursued
        .mob
        .revise(&goal.item.id, "revised while the pursuit is attached")
        .await;
    pursued.mob.wait_calls(&session, base + 2).await;
    pursued.settled().await;
    assert!(matches!(
        start_pass_read(&pursued, &goal).await,
        AttentionStartPass::Complete { .. }
    ));

    pursued.no_start_outstanding().await;
    pursued.pursuit.forget(&mob_id);
    assert_eq!(pursued.pursuit.host_start_pass(&mob_id), None);
    assert_eq!(
        start_pass_read(&pursued, &goal).await,
        AttentionStartPass::NotRun {
            reason: AttentionStartPassNotRunReason::NoPassBegan
        }
    );
    pursued
        .mob
        .revise(&goal.item.id, "revised after the host forgot the mob")
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 2,
        "a write of a forgotten mob's realm starts no turn"
    );

    pursued
        .pursuit
        .attach(&pursued.mob.handle)
        .expect("attach the pursuit again");
    let again = complete_pass(&pursued, None).await;
    assert_ne!(again.pass_id, pass.pass_id);
    pursued.mob.wait_calls(&session, base + 3).await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 3,
        "the new attach's pass starts the one turn the write made meanwhile owes"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// Keep the ledger, witness and session ID. A lost reply is recoverable
/// on the original SQLite history. Even after a replacement store has
/// established its own history, it cannot admit this attempt.
#[tokio::test]
async fn store_presence_does_not_prove_attention_handover_continuity() {
    use crate::runtime::workgraph_pursuit::{continuation_of_started_turn, hand_over_target};
    use meerkat::{AttentionTurnHandOverAgain as Again, AttentionTurnHandOverDeduplication};
    use meerkat_runtime::{
        AcceptOutcome, Input, MeerkatMachine, SessionServiceRuntimeExt, SqliteRuntimeStore,
    };

    // Lose the reply after real keyed admission. The ledger sees only
    // Failed. Keep the runtime answer in the error for the test to inspect.
    struct LostReply<'a> {
        runtime: MeerkatMachine,
        session: &'a SessionId,
        projection: &'a meerkat::AttentionContextProjection,
    }

    #[async_trait]
    impl meerkat::AttentionTurnHandOver for LostReply<'_> {
        type Error = AcceptOutcome;

        async fn hand_over(
            &self,
            turn: &meerkat::StartedAttentionTurn,
        ) -> Result<(), meerkat::AttentionTurnHandOverError<Self::Error>> {
            let prepared = meerkat::surface::workgraph_attention_continuation(self.projection)
                .expect("prepare a fresh continuation");
            let input = Input::Continuation(continuation_of_started_turn(prepared, turn));
            let outcome = self
                .runtime
                .accept_input(self.session, input)
                .await
                .expect("runtime admission");
            Err(meerkat::AttentionTurnHandOverError::Failed(outcome))
        }
    }

    let pursued = Pursued::new("pursuit-replaced-runtime", false).await;
    let mob = &pursued.mob;
    let (member, session) = mob.spawn("owner").await;
    let goal = mob
        .goal("work for the owner", mob.owner_target(&member))
        .await;
    let projection = mob.projection(&goal).await;
    let directory = tempfile::tempdir().expect("runtime directory");
    let open = |name: &str| {
        let store = SqliteRuntimeStore::new_whole_blob(directory.path().join(name))
            .expect("open runtime store");
        LostReply {
            runtime: MeerkatMachine::persistent_without_blobs(Arc::new(store))
                .expect("persistent machine"),
            session: &session,
            projection: &projection,
        }
    };
    let first = open("original.sqlite");
    first
        .runtime
        .register_session(session.clone())
        .await
        .expect("register");
    let target = hand_over_target(Some(&first.runtime), &session).await;
    assert_eq!(
        target.deduplication,
        AttentionTurnHandOverDeduplication::NotStated
    );
    assert_ne!(target.name, session.to_string());
    let (attempt, original) = match mob
        .workgraph
        .offer_owed_attention_turn(&goal.item, &goal.attention, &target.name, &first)
        .await
        .expect("record start")
    {
        meerkat::AttentionTurnStart::HandOverFailed {
            attempt,
            error: AcceptOutcome::Accepted { input_id, .. },
            ..
        } => (attempt, input_id),
        other => panic!("expected lost reply after admission, got {other:?}"),
    };
    drop(first);

    for (name, expected) in [
        (
            "original.sqlite",
            AttentionTurnHandOverDeduplication::DurableForTheTarget,
        ),
        (
            "replacement.sqlite",
            AttentionTurnHandOverDeduplication::NotStated,
        ),
        (
            "replacement.sqlite",
            AttentionTurnHandOverDeduplication::DurableForTheTarget,
        ),
    ] {
        let next = open(name);
        next.runtime
            .register_session(session.clone())
            .await
            .expect("recover");
        let observed = hand_over_target(Some(&next.runtime), &session).await;
        assert_eq!(observed.deduplication, expected);
        let retry = async |statement| {
            mob.workgraph
                .hand_over_attention_turn_again(&attempt, &observed.name, statement, &next)
                .await
                .expect("classify outstanding attempt")
        };
        if name == "original.sqlite" {
            assert_eq!(observed.name, target.name);
            assert!(matches!(
                retry(AttentionTurnHandOverDeduplication::NotStated).await,
                Again::NotHandedOver(meerkat::AttentionTurnNotHandedOverAgain::DoNotResubmit)
            ));
            match retry(observed.deduplication).await {
                Again::HandOverFailed {
                    error: AcceptOutcome::Deduplicated { existing_id, .. },
                } => assert_eq!(existing_id, original),
                other => panic!("expected original admission, got {other:?}"),
            }
        } else {
            assert_ne!(observed.name, target.name);
            assert!(matches!(
                retry(observed.deduplication).await,
                Again::NotHandedOver(meerkat::AttentionTurnNotHandedOverAgain::AnotherTarget)
            ));
        }
    }
    assert_eq!(
        weighing_row(&pursued, &goal).await,
        (
            meerkat::AttentionWeighingRecordValue::Started,
            1,
            goal.item.revision
        )
    );
    mob.handle.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_memory_store_cannot_attest_a_durable_attention_target() {
    let runtime = meerkat_runtime::MeerkatMachine::persistent_without_blobs(Arc::new(
        meerkat_runtime::store::InMemoryRuntimeStore::new(),
    ))
    .expect("a configured store");
    assert!(runtime.has_runtime_persistence());
    let session = SessionId::new();
    for _ in 0..2 {
        let target =
            crate::runtime::workgraph_pursuit::hand_over_target(Some(&runtime), &session).await;
        assert_eq!(target.name, session.to_string());
        assert_eq!(
            target.deduplication,
            meerkat::AttentionTurnHandOverDeduplication::NotStated
        );
    }
}

/// A start can commit before admission reaches the runtime. The intact
/// history supports that first delivery after restart. A legacy start for
/// the bare session has no such binding, even beside the same store.
#[tokio::test]
async fn only_a_start_bound_to_the_reopened_history_can_recover_before_admission() {
    use crate::runtime::workgraph_pursuit::hand_over_target;
    use meerkat::{AttentionTurnHandOverAgain as Again, AttentionTurnStart as Start};
    use meerkat_runtime::{MeerkatMachine, SqliteRuntimeStore};

    // The owner can have just one active attention binding in this
    // namespace. Exercise both histories with their own real owner.
    for legacy_start in [false, true] {
        let pursued = Pursued::new("pursuit-before-admission", false).await;
        let mob = &pursued.mob;
        let (member, session) = mob.spawn("owner").await;
        let directory = tempfile::tempdir().expect("runtime directory");
        let open = || {
            let store = SqliteRuntimeStore::new_whole_blob(directory.path().join("runtime.sqlite"))
                .expect("open runtime");
            MeerkatMachine::persistent_without_blobs(Arc::new(store)).expect("persistent machine")
        };
        let first = open();
        let bound = hand_over_target(Some(&first), &session).await;
        let legacy = meerkat::workgraph_attention_session_handover_target(&session);
        let name = if legacy_start { &legacy } else { &bound.name };
        let turn = {
            let goal = mob.goal("held start", mob.owner_target(&member)).await;
            match mob
                .workgraph
                .offer_owed_attention_turn(&goal.item, &goal.attention, name, &HeldBeforeAdmission)
                .await
                .expect("start")
            {
                Start::HandedOver(turn) => turn,
                other => panic!("expected a held start, got {other:?}"),
            }
        };
        drop(first);

        let reopened = open();
        let target = hand_over_target(Some(&reopened), &session).await;
        let retried = {
            mob.workgraph
                .hand_over_attention_turn_again(
                    turn.attempt(),
                    &target.name,
                    target.deduplication,
                    &HeldBeforeAdmission,
                )
                .await
                .expect("classify outstanding start")
        };
        if legacy_start {
            assert!(matches!(
                retried,
                Again::NotHandedOver(meerkat::AttentionTurnNotHandedOverAgain::AnotherTarget)
            ));
        } else {
            assert!(matches!(retried, Again::HandedOver(recovered) if recovered == turn));
        }
        mob.handle.shutdown().await.expect("shutdown");
    }
}

/// The hand-over of a started turn. The prepared continuation of a
/// binding's projection becomes the hand-over of one start: it is keyed by
/// that start's attempt (the WorkGraph's own key for it, in place of the
/// projection's), it carries the started turn on its overlay beside the
/// projection, and everything else of it is as prepared: durable, queued,
/// under the binding's supersession key, with the turn's notice.
#[tokio::test]
async fn the_hand_over_of_a_started_turn_is_keyed_by_its_attempt_and_carries_it() {
    let pursued = Pursued::new("pursuit-hand-over-shape", false).await;
    let (member, _session) = pursued.mob.spawn("owner").await;
    let goal = pursued
        .mob
        .goal("pursued work", pursued.mob.owner_target(&member))
        .await;
    let projection = pursued.mob.projection(&goal).await;
    let prepared = meerkat::surface::workgraph_attention_continuation(&projection)
        .expect("the prepared continuation");
    let turn = meerkat::StartedAttentionTurn::from_carrier(&serde_json::json!({
        "version": 1,
        "attempt": {
            "realm_id": projection.work_ref.realm_id,
            "namespace": projection.work_ref.namespace.as_str(),
            "binding_id": projection.binding_id.as_str(),
            "starts": 3,
        },
        "item_revision": 7,
    }))
    .expect("a started turn");

    let handed =
        crate::runtime::workgraph_pursuit::continuation_of_started_turn(prepared.clone(), &turn);

    assert_eq!(
        handed.header.durability,
        meerkat_runtime::InputDurability::Durable
    );
    assert_eq!(
        handed.handling_mode,
        meerkat_core::types::HandlingMode::Queue
    );
    assert_eq!(
        handed.continuation_kind,
        meerkat_runtime::ContinuationKind::WorkgraphAttention
    );
    assert_eq!(
        handed.header.idempotency_key,
        Some(meerkat_runtime::IdempotencyKey::new(
            meerkat::workgraph_attention_attempt_continuation_key(turn.attempt())
        )),
        "the hand-over is keyed by the attempt"
    );
    assert_ne!(
        handed.header.idempotency_key, prepared.header.idempotency_key,
        "the projection's key is not the hand-over's"
    );
    assert_eq!(
        handed.header.supersession_key,
        prepared.header.supersession_key
    );
    assert_eq!(handed.turn_append, prepared.turn_append);
    let overlay = handed
        .turn_tool_overlay
        .as_ref()
        .expect("the hand-over's overlay");
    assert_eq!(
        meerkat::workgraph_attention_started_turn_from_overlay(Some(overlay))
            .expect("the carried turn is readable"),
        Some(turn),
        "the overlay carries the started turn"
    );
    // The carrier is the only thing the hand-over added to the overlay.
    let mut without_the_carrier = overlay.clone();
    without_the_carrier
        .dispatch_context
        .remove(meerkat::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY);
    assert_eq!(Some(without_the_carrier), prepared.turn_tool_overlay);

    // A TURN AFTER AN INCOMPLETE END SAYS SO. The started turn names an
    // earlier start of its binding that ended incomplete. The hand-over
    // puts the words for that before the notice its model reads, and
    // changes nothing else of the notice or of the continuation.
    let after_an_incomplete_end = meerkat::StartedAttentionTurn::from_carrier(&serde_json::json!({
        "version": 1,
        "attempt": {
            "realm_id": projection.work_ref.realm_id,
            "namespace": projection.work_ref.namespace.as_str(),
            "binding_id": projection.binding_id.as_str(),
            "starts": 3,
        },
        "item_revision": 7,
        "earlier_incomplete_end_starts": 2,
    }))
    .expect("a started turn that names an earlier incomplete end");
    assert_eq!(
        after_an_incomplete_end.earlier_incomplete_end_starts(),
        Some(2)
    );
    let told = crate::runtime::workgraph_pursuit::continuation_of_started_turn(
        prepared.clone(),
        &after_an_incomplete_end,
    );
    let words = crate::runtime::workgraph_pursuit::earlier_incomplete_end_words(2);
    assert!(
        words.contains("start 2") && words.contains("not known"),
        "the words name the earlier start and say that what it did is not known: {words}"
    );
    let body_of = |continuation: &meerkat_runtime::ContinuationInput| match continuation
        .turn_append
        .as_ref()
        .map(|append| &append.content)
    {
        Some(meerkat_core::lifecycle::run_primitive::CoreRenderable::SystemNotice {
            body, ..
        }) => body.clone().expect("the turn's notice has a body"),
        other => panic!("expected the turn's system notice, got {other:?}"),
    };
    assert_eq!(
        body_of(&told),
        format!("{words}\n\n{}", body_of(&prepared)),
        "the words stand before the notice the turn's model reads"
    );
    let mut as_prepared = told.clone();
    as_prepared.turn_append = prepared.turn_append.clone();
    as_prepared.turn_tool_overlay = handed.turn_tool_overlay.clone();
    assert_eq!(
        serde_json::to_value(&as_prepared).expect("the continuation as JSON"),
        serde_json::to_value(&handed).expect("the continuation as JSON"),
        "nothing but the notice's body and the carried turn differs from a hand-over that \
         names no incomplete end"
    );
}

/// What the pursuit reports to the start entry when a hand-over did not
/// happen. Two typed answers are refusals, which make the entry take the
/// start back: the member session's own refusal of the input before it
/// accepted it, and the mob's answer that the member was not made ready
/// and nothing was delivered. Every other error is a failure, which leaves
/// the record "started": another verdict of the session's admission, a
/// member whose restore failed, a member without a local session, an
/// internal error.
#[test]
fn only_a_typed_answer_that_nothing_was_delivered_is_reported_as_a_refusal() {
    use meerkat::AttentionTurnHandOverError as Reported;
    use meerkat_runtime::RuntimeDriverError;

    let session_id = SessionId::new();
    let not_admitted = |error: RuntimeDriverError| MobError::MemberInputRefused {
        session_id: session_id.clone(),
        error,
    };
    let report = crate::runtime::workgraph_pursuit::hand_over_error;

    let stale = MobError::StaleFenceToken {
        runtime_id: crate::AgentRuntimeId::initial(AgentIdentity::from("moved")),
        expected: crate::FenceToken::new(2),
        actual: crate::FenceToken::new(1),
    };
    assert!(matches!(
        report(stale),
        Reported::Refused(MobError::StaleFenceToken { .. })
    ));

    let closed = MobError::AdmissionClosed {
        mob_id: crate::MobId::from("closed-before-admission"),
        reason: crate::runtime::MobAdmissionCloseReason::IdleClose,
    };
    assert!(matches!(
        report(closed),
        Reported::Refused(MobError::AdmissionClosed { .. })
    ));

    assert!(matches!(
        report(not_admitted(RuntimeDriverError::BuildReleasePending {
            state: meerkat_runtime::RuntimeState::Running,
        })),
        Reported::Refused(MobError::MemberInputRefused { .. })
    ));

    for kind in [
        meerkat_core::OperationRefusalKind::ReprepareRequired,
        meerkat_core::OperationRefusalKind::Denied,
        meerkat_core::OperationRefusalKind::MalformedFacts,
    ] {
        let reported = report(not_admitted(RuntimeDriverError::InputRefused {
            refusal: meerkat_core::OperationRefused::new(kind),
        }));
        assert!(
            matches!(
                reported,
                Reported::Refused(MobError::MemberInputRefused {
                    error: RuntimeDriverError::InputRefused { .. },
                    ..
                })
            ),
            "expected a refusal for {kind:?}, got {reported:?}"
        );
    }
    for refusal in [
        crate::MemberWakeRefusal::BuildPreparationRetry,
        crate::MemberWakeRefusal::WakeTimedOut,
        crate::MemberWakeRefusal::Retiring,
    ] {
        let reported = report(MobError::MemberWakeRefused {
            member_id: AgentIdentity::from("owner"),
            refusal,
        });
        assert!(
            matches!(
                reported,
                Reported::Refused(MobError::MemberWakeRefused { .. })
            ),
            "expected a refusal for a refused wake, got {reported:?}"
        );
    }
    for failure in [
        not_admitted(RuntimeDriverError::Destroyed),
        not_admitted(RuntimeDriverError::NotReady {
            state: meerkat_runtime::RuntimeState::Running,
        }),
        not_admitted(RuntimeDriverError::ControllerInUse),
        not_admitted(RuntimeDriverError::ValidationFailed {
            reason: "the input is not valid".to_string(),
        }),
        MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "the member has no local session".to_string(),
        },
        MobError::MemberNotFound(AgentIdentity::from("missing-without-ingress-evidence")),
        MobError::ActorReplyChannelClosed,
        MobError::Internal("the admission was not forwarded".to_string()),
    ] {
        let reported = report(failure);
        assert!(
            matches!(reported, Reported::Failed(_)),
            "expected a failure, got {reported:?}"
        );
    }
}

/// A START WHOSE COMMIT IS NOT KNOWN IS RECORDED AS THAT. The WorkGraph's
/// start entry answers a failed commit call of a start as a refusal of its
/// own (`AttentionTurnRefusal::CommitNotKnown`). The pass records the
/// decision of that name for the binding, which the goal status read
/// answers as `commit_not_known`: never `store_error`, which would say that
/// the store failed and nothing of whether the start is recorded. The
/// refusals for which the pass has no word of its own stay `store_error`.
#[test]
fn a_start_whose_commit_is_not_known_is_recorded_as_commit_not_known() {
    use meerkat::AttentionStartPassDecision as Decision;
    use meerkat::AttentionTurnRefusal as Refusal;

    let decide = crate::runtime::workgraph_pursuit::decision_for_refusal;

    let decision = decide(Refusal::CommitNotKnown {
        detail: "the commit call failed".to_string(),
    });
    assert_eq!(
        serde_json::to_value(&decision).expect("the decision's wire form"),
        serde_json::json!({ "kind": "commit_not_known" }),
        "a commit that is not known reads as itself in the pass"
    );
    assert_eq!(decision, Decision::CommitNotKnown);

    for (refusal, which) in [
        (
            Refusal::EarlierLedgerVersion { version: 1 },
            "an earlier ledger version",
        ),
        (
            Refusal::AcknowledgmentAwaitsALaterStart {
                outstanding_starts: 2,
            },
            "an acknowledgment that awaits a later start",
        ),
        (
            Refusal::AnnouncementOutstanding,
            "an announcement that is outstanding",
        ),
    ] {
        assert_eq!(
            decide(refusal),
            Decision::StoreError,
            "{which} has no word of its own in the pass"
        );
    }
}

/// A STORE WRITTEN PAST THE LEDGER IS RECORDED AS THAT. The WorkGraph's
/// start entry refuses with a cause of its own when the witness carries the
/// ledger and the store was written past it
/// (`AttentionTurnRefusal::StoreWrittenPastTheLedger`). The pass records the
/// decision of that name for the binding, which the goal status read
/// answers as `store_written_past_the_ledger`: never
/// `continuity_not_carried`, which would say the witness does not carry the
/// ledger, and never `store_error`.
#[test]
fn a_store_written_past_the_ledger_is_recorded_under_its_own_word() {
    use meerkat::AttentionStartPassDecision as Decision;
    use meerkat::AttentionTurnRefusal as Refusal;

    let decision =
        crate::runtime::workgraph_pursuit::decision_for_refusal(Refusal::StoreWrittenPastTheLedger);
    assert_eq!(
        serde_json::to_value(&decision).expect("the decision's wire form"),
        serde_json::json!({ "kind": "store_written_past_the_ledger" }),
        "a store written past the ledger reads as itself in the pass"
    );
    assert_eq!(decision, Decision::StoreWrittenPastTheLedger);
}

/// A pass's counts are the count of its answers and, apart, of the three
/// answers that say a start was recorded.
#[test]
fn a_pass_counts_what_it_asked_and_the_starts_it_recorded() {
    use meerkat::AttentionStartPassDecision as Decision;

    let asked = |binding: &str, decision: Decision| crate::WorkGraphPursuitPassBinding {
        binding_id: meerkat::WorkAttentionBindingId::new(binding).expect("a binding id"),
        item_id: meerkat::WorkItemId::new("item").expect("an item id"),
        member: AgentIdentity::from("owner"),
        decision,
    };
    let mut pass = crate::WorkGraphPursuitPass {
        pass_id: "pass".to_string(),
        mob_id: crate::MobId::from("mob".to_string()),
        realm_id: "realm".to_string(),
        namespace: meerkat::WorkNamespace::default(),
        turn_starts_enabled: true,
        started_at: chrono::Utc::now(),
        ended_at: None,
        complete: false,
        bindings: Vec::new(),
    };
    assert_eq!(pass.counts(), crate::WorkGraphPursuitPassCounts::default());

    pass.bindings = vec![
        asked("a", Decision::HandedOver { starts: 1 }),
        asked("b", Decision::HandOverFailed { starts: 2 }),
        asked(
            "h",
            Decision::HandOverRefused {
                starts: 5,
                withdrawn: true,
            },
        ),
        asked("c", Decision::HandedOver { starts: 4 }),
        asked("d", Decision::UpToDate),
        asked("e", Decision::AlreadyStarted { starts: Some(1) }),
        asked("f", Decision::OptedOut),
        asked("g", Decision::WitnessNotHeld),
    ];
    assert_eq!(
        pass.counts(),
        crate::WorkGraphPursuitPassCounts {
            asked: 8,
            handed_over: 2,
            hand_over_refused: 1,
            hand_over_failed: 1,
        }
    );
}

// --- the ledger's record of a turn the pursuit starts ---

/// What the attention ledger holds for `goal`'s binding, as the goal status
/// read of the mob's realm shows it: the record's value, its count of
/// starts and the item revision it stands at.
async fn weighing_row(
    pursued: &Pursued,
    goal: &meerkat::GoalCreateResult,
) -> (meerkat::AttentionWeighingRecordValue, u64, u64) {
    let read = pursued
        .mob
        .workgraph
        .goal_attention_status(meerkat::GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
        .attention_weighing;
    match read {
        Some(meerkat::AttentionWeighingView::Row {
            record,
            starts,
            item_revision,
            ..
        }) => (record, starts, item_revision),
        other => panic!("expected the binding's row, got {other:?}"),
    }
}

/// A HOST START BESIDE AN OUTSTANDING START. A write's turn was started and
/// handed over, and the member is still in it. A second attach is a second
/// host start: its pass is answered that the start is outstanding, records
/// that answer with the attempt's count, and hands nothing over again. The
/// member takes the one turn, and the record then reads "weighed".
#[tokio::test]
async fn a_start_time_pass_leaves_an_outstanding_start_as_it_is() {
    use meerkat::AttentionStartPassDecision as Decision;
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-outstanding-start", true).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);
    let first_pass = complete_pass(&pursued, None).await;

    pursued.mob.gate.armed.store(true, Ordering::SeqCst);
    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    tokio::time::timeout(WAIT, pursued.mob.gate.entered.notified())
        .await
        .expect("the member's turn is running");
    pursued.mob.gate.armed.store(false, Ordering::SeqCst);
    assert_eq!(
        weighing_row(&pursued, &goal).await,
        (Record::Started, 1, goal.item.revision),
        "the start is recorded at the revision the write left the item at"
    );

    pursued
        .pursuit
        .attach(&pursued.mob.handle)
        .expect("attach the pursuit again");
    let pass = complete_pass(&pursued, Some(&first_pass.pass_id)).await;
    assert_eq!(
        pass.bindings
            .iter()
            .find(|asked| asked.binding_id == goal.attention.binding_id)
            .map(|asked| asked.decision.clone()),
        Some(Decision::AlreadyStarted { starts: Some(1) }),
        "the pass is answered that the start is outstanding"
    );
    assert_eq!(
        (
            pass.counts().handed_over,
            pass.counts().hand_over_refused,
            pass.counts().hand_over_failed
        ),
        (0, 0, 0),
        "nothing is handed over again"
    );
    assert_eq!(
        weighing_row(&pursued, &goal).await,
        (Record::Started, 1, goal.item.revision),
        "the record is as it was"
    );

    pursued.mob.gate.release.notify_one();
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.settled().await;
    pursued.settled().await;
    assert_eq!(
        pursued.mob.calls(&session),
        base + 1,
        "the member takes the one turn that was started"
    );
    assert_eq!(
        weighing_row(&pursued, &goal).await,
        (Record::Weighed, 1, goal.item.revision)
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// The hand-over of a row that asks the start entry itself: the turn goes
/// to the member's session as the pursuit hands it over, and the row keeps
/// its handle.
struct KeepsTheHandle<'a> {
    mob: &'a MobHandle,
    member: &'a AgentIdentity,
    prepared: meerkat_runtime::ContinuationInput,
    handle: std::sync::Mutex<Option<crate::MemberTurnHandle>>,
}

#[async_trait]
impl meerkat::AttentionTurnHandOver for KeepsTheHandle<'_> {
    type Error = MobError;

    async fn hand_over(
        &self,
        turn: &meerkat::StartedAttentionTurn,
    ) -> Result<(), meerkat::AttentionTurnHandOverError<MobError>> {
        let continuation = crate::runtime::workgraph_pursuit::continuation_of_started_turn(
            self.prepared.clone(),
            turn,
        );
        let handle = self
            .mob
            .start_attention_continuation(
                self.member,
                &self
                    .mob
                    .resolve_bridge_session_id(self.member)
                    .await
                    .expect("bound session"),
                continuation,
            )
            .await?;
        *self.handle.lock().expect("the kept handle") = Some(handle);
        Ok(())
    }
}

/// THE ORDER AT A TURN'S END. No pursuit is attached: the row asks the
/// start entry for a written goal and hands the recorded start to the
/// member's session exactly as the pursuit does, keeping the turn's
/// handle. While the turn runs the record reads "started". When the handle
/// answers, the record already reads "weighed" at the revision the turn
/// was started at: the turn's executor recorded the completion before the
/// handle answered, so whoever waits for the handle reads a settled record.
#[tokio::test]
async fn a_turns_completion_is_recorded_before_its_handle_answers() {
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-completion-order", false).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    let projection = pursued.mob.projection(&goal).await;
    let hand_over = KeepsTheHandle {
        mob: &pursued.mob.handle,
        member: &member,
        prepared: meerkat::surface::workgraph_attention_continuation(&projection)
            .expect("the prepared continuation"),
        handle: std::sync::Mutex::new(None),
    };

    pursued.mob.gate.armed.store(true, Ordering::SeqCst);
    let started = pursued
        .mob
        .workgraph
        .offer_owed_attention_turn(
            &goal.item,
            &goal.attention,
            &session.to_string(),
            &hand_over,
        )
        .await;
    let turn = match started {
        Ok(meerkat::AttentionTurnStart::HandedOver(turn)) => turn,
        other => panic!("expected the turn handed over, got {other:?}"),
    };
    tokio::time::timeout(WAIT, pursued.mob.gate.entered.notified())
        .await
        .expect("the member's turn is running");
    pursued.mob.gate.armed.store(false, Ordering::SeqCst);
    assert_eq!(
        weighing_row(&pursued, &goal).await,
        (Record::Started, 1, turn.item_revision())
    );

    let handle = hand_over
        .handle
        .lock()
        .expect("the kept handle")
        .take()
        .expect("the hand-over kept the turn's handle");
    pursued.mob.gate.release.notify_one();
    let end = tokio::time::timeout(WAIT, handle.exact_terminal())
        .await
        .expect("the turn's handle answers")
        .expect("the turn's terminal");
    // Read at once, with no wait between the handle's answer and the read.
    let after = weighing_row(&pursued, &goal).await;
    assert!(
        matches!(
            end,
            crate::runtime::handle::ExactTurnTerminal::Runtime(
                meerkat_runtime::completion::CompletionOutcome::Completed(_)
                    | meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult
            )
        ),
        "the turn ran to its end: {end:?}"
    );
    assert_eq!(
        after,
        (Record::Weighed, 1, turn.item_revision()),
        "the completion is recorded before the handle answers"
    );
    assert_eq!(pursued.mob.calls(&session), base + 1);
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A START WHOSE INPUT NEVER RUNS. The member is held in a prompt's turn
/// when a write owes it a turn: the pursuit records the start and hands it
/// over, and the continuation waits behind the prompt. A later input of
/// the binding's supersession key (a continuation of the same binding,
/// handed to the session by the row) supersedes it while it waits, so the
/// started turn's input ends without running. The pursuit, which waits for
/// that turn's end, asks the WorkGraph to take the start back: the record
/// no longer reads "started", that start stays counted, and nothing is
/// owed to a completion that will never come.
#[tokio::test]
async fn a_start_whose_input_is_superseded_before_it_runs_is_taken_back() {
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-superseded-start", true).await;
    let (member, session) = pursued.mob.spawn("owner").await;
    let created = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal("work for the owner", pursued.mob.owner_target(&member))
        .await;
    // The creation's own turn runs and ends first: it is the binding's
    // first start.
    pursued.mob.wait_calls(&session, created + 1).await;
    pursued.settled().await;
    pursued.no_start_outstanding().await;
    let base = pursued.mob.calls(&session);

    // The member is held in a prompt's turn.
    pursued.mob.gate.armed.store(true, Ordering::SeqCst);
    let prompt = pursued
        .mob
        .handle
        .member(&member)
        .await
        .expect("member handle")
        .start_turn(
            ContentInput::Text("a question from the host".to_string()),
            HandlingMode::Queue,
            crate::MemberTurnOptions::new(),
            None,
        )
        .await
        .expect("the host's prompt is admitted");
    tokio::time::timeout(WAIT, pursued.mob.gate.entered.notified())
        .await
        .expect("the prompt's turn is running");
    pursued.mob.gate.armed.store(false, Ordering::SeqCst);

    // The write: its start is recorded and handed over, and waits.
    pursued
        .mob
        .revise(&goal.item.id, "revised by the host")
        .await;
    pursued.settled().await;
    let written = pursued
        .mob
        .workgraph
        .get(None, None, goal.item.id.clone())
        .await
        .expect("read the item");
    assert_eq!(
        weighing_row(&pursued, &goal).await,
        (Record::Started, 2, written.revision),
        "the write's turn is the binding's second start"
    );

    // A later continuation of the same binding supersedes the waiting one.
    let projection = pursued.mob.projection(&goal).await;
    let superseding = pursued
        .mob
        .handle
        .start_attention_continuation(
            &member,
            &session,
            // Handed over as a start of the row's own, as the door takes
            // one: a count the ledger never recorded for the binding.
            super::as_a_started_attention_turn(
                meerkat::surface::workgraph_attention_continuation(&projection)
                    .expect("a continuation of the binding"),
                &projection,
                99,
            ),
        )
        .await
        .expect("the later continuation is admitted");
    tokio::time::timeout(WAIT, async {
        while weighing_row(&pursued, &goal).await.0 == Record::Started {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the superseded turn's start is taken back");
    let taken_back = weighing_row(&pursued, &goal).await;
    assert_eq!(
        (taken_back.1, pursued.mob.calls(&session)),
        (2, base),
        "the start stays counted, and no model was called for it: {taken_back:?}"
    );

    pursued.mob.gate.release.notify_one();
    tokio::time::timeout(WAIT, prompt.wait())
        .await
        .expect("the prompt's turn ends")
        .expect("the prompt's turn ran");
    tokio::time::timeout(WAIT, superseding.wait())
        .await
        .expect("the later continuation's turn ends")
        .expect("the later continuation's turn ran");
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

// --- after a run that ended incomplete ---

/// Who writes the item in the rows of an incomplete end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    /// A write nobody is named for: the host's own door, which
    /// authenticates nobody (its stdin, an open console).
    NobodyNamed,
    /// The member that pursues the item, through its own WorkGraph tools.
    ThePursuerItself,
    /// Another member, which does not pursue the item, through its own
    /// WorkGraph tools.
    AnotherMember,
    /// A host operator a door authenticated.
    AHostOperator,
}

impl Writer {
    const ALL: [Self; 4] = [
        Self::NobodyNamed,
        Self::ThePursuerItself,
        Self::AnotherMember,
        Self::AHostOperator,
    ];

    /// Whether the write is attributed to a named writer other than the
    /// pursuer: the one kind of write that owes a turn after an
    /// incomplete end.
    fn is_another_by_name(self) -> bool {
        match self {
            Self::NobodyNamed | Self::ThePursuerItself => false,
            Self::AnotherMember | Self::AHostOperator => true,
        }
    }

    /// The name of the pursuing member of this writer's part of a row.
    fn pursuer_name(self) -> &'static str {
        match self {
            Self::NobodyNamed => "pursuer-of-nobody-named",
            Self::ThePursuerItself => "pursuer-that-writes",
            Self::AnotherMember => "pursuer-beside-a-member",
            Self::AHostOperator => "pursuer-beside-an-operator",
        }
    }

    /// The service this writer's write goes through: the mob's realm of
    /// the host's WorkGraph, with the origin a production composition
    /// gives such a writer.
    fn service(
        self,
        pursued: &Pursued,
        pursuer: &AgentIdentity,
        outsider: &AgentIdentity,
    ) -> meerkat::WorkGraphService {
        let key = |member: &AgentIdentity| {
            crate::lower_agent_identity_owner_key(pursued.mob.handle.mob_id(), member)
                .expect("the member's key")
        };
        let host = pursued.mob.workgraph.clone();
        match self {
            Self::NobodyNamed => host,
            Self::ThePursuerItself => {
                host.with_commit_origin(meerkat::WorkGraphCommitOrigin::Member(key(pursuer)))
            }
            Self::AnotherMember => {
                host.with_commit_origin(meerkat::WorkGraphCommitOrigin::Member(key(outsider)))
            }
            Self::AHostOperator => {
                host.with_commit_origin(meerkat::WorkGraphCommitOrigin::Operator {
                    principal: "operator-of-the-row".to_string(),
                })
            }
        }
    }
}

/// A member whose attention is bound to a goal and whose first turn, the
/// one the goal's creation owes, is over.
struct AtRest {
    member: AgentIdentity,
    session: SessionId,
    goal: meerkat::GoalCreateResult,
    /// The member's model calls so far.
    base: usize,
}

async fn a_pursuer_at_rest(pursued: &Pursued, name: &str) -> AtRest {
    let (member, session) = pursued.mob.spawn(name).await;
    let created = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal(
            &format!("work for {name}"),
            pursued.mob.owner_target(&member),
        )
        .await;
    pursued.mob.wait_calls(&session, created + 1).await;
    pursued.settled().await;
    pursued.no_start_outstanding().await;
    let base = pursued.mob.calls(&session);
    AtRest {
        member,
        session,
        goal,
        base,
    }
}

/// Start `starts` of the goal's binding as a row names it, to read what
/// a runtime holds of its input. The key of that input is made of the
/// attempt alone.
fn start_of(
    goal: &meerkat::GoalCreateResult,
    starts: u64,
    item_revision: u64,
) -> meerkat::StartedAttentionTurn {
    let work_ref = &goal.attention.work_ref;
    meerkat::StartedAttentionTurn::from_carrier(&serde_json::json!({
        "version": 1,
        "attempt": {
            "realm_id": work_ref.realm_id,
            "namespace": work_ref.namespace.as_str(),
            "binding_id": goal.attention.binding_id.as_str(),
            "starts": starts,
        },
        "item_revision": item_revision,
    }))
    .expect("a started turn")
}

/// Wait until the runtime of the member's session holds the input of
/// `turn` as ended without a completed run, and answer what it holds.
async fn run_ended_without_completing(
    pursued: &Pursued,
    session: &SessionId,
    turn: &meerkat::StartedAttentionTurn,
) -> meerkat::AttentionTurnRunEnd {
    use meerkat::surface::WorkGraphAttentionTurnRunRead as Read;

    let runtime = pursued
        .mob
        .handle
        .runtime_adapter
        .as_ref()
        .expect("the mob's runtime");
    let mut last = None;
    let ended = tokio::time::timeout(WAIT, async {
        loop {
            let read = meerkat::surface::workgraph_attention_turn_run_read(
                runtime.as_ref(),
                session,
                turn,
            )
            .await;
            if let Read::OnRecord(end) = read
                && end.terminal == meerkat::AttentionTurnRunTerminal::EndedWithoutCompleting
            {
                return end;
            }
            last = Some(read);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    ended.unwrap_or_else(|_| {
        panic!(
            "the run of start {} was not read as ended without completing; last read: {last:?}",
            turn.starts()
        )
    })
}

/// Wait until the member on `session` was called `count` times for the
/// turn a named writer's write owes. When the turn does not come the row
/// says what the ledger holds for the binding and where the item stands.
async fn the_owed_turn_comes(
    pursued: &Pursued,
    goal: &meerkat::GoalCreateResult,
    session: &SessionId,
    count: usize,
    writer: Writer,
) {
    let came = tokio::time::timeout(WAIT, async {
        while pursued.mob.calls(session) < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    if came.is_err() {
        let item = pursued
            .mob
            .workgraph
            .get(None, None, goal.item.id.clone())
            .await
            .expect("read the item");
        let status = pursued
            .mob
            .workgraph
            .goal_attention_status(meerkat::GoalStatusRequest {
                binding_id: goal.attention.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the goal status read");
        panic!(
            "{writer:?}: the turn the named write owes did not come: the member was called {} \
             time(s), {count} expected; the item stands at revision {}; the ledger holds {:?}; \
             the host's pass: {:?}",
            pursued.mob.calls(session),
            item.revision,
            status.attention_weighing,
            status.attention_start_pass
        );
    }
}

/// Wait until the record of the goal's binding reads `record`.
async fn record_reads(
    pursued: &Pursued,
    goal: &meerkat::GoalCreateResult,
    record: meerkat::AttentionWeighingRecordValue,
    why: &str,
) {
    let reached = tokio::time::timeout(WAIT, async {
        while weighing_row(pursued, goal).await.0 != record {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    if reached.is_err() {
        let reads = weighing_row(pursued, goal).await;
        panic!("{why}: the record reads {reads:?}, {record:?} expected");
    }
}

/// A WRITE BEHIND A TURN THAT THEN ENDS INCOMPLETE, for each of the four
/// writers. A host write owes the pursuer its second turn, which is
/// started, handed over and held in its run. While it runs the writer
/// writes the item: the record stays "started" and nothing more is handed
/// over. Then the run fails, each time the runtime stages it, and the
/// runtime abandons the input: no completion is recorded and none is made
/// up. The pursuit is told of the turn's end once the runtime holds the
/// input's terminal, reads the run, and the WorkGraph records the start as
/// ended incomplete.
///
/// What is owed then is the WorkGraph's answer from who wrote behind the
/// turn. For a write nobody is named for, and for the pursuer's own write,
/// nothing: the record reads "ended incomplete" and the member is not
/// called. For another member's own tool write and for a host operator's
/// write, one turn, with nothing further written by anybody: the write
/// was marked while the turn ran and waited behind it. The member is
/// called once more, and that turn carries the count of the start that
/// ended incomplete, which the hand-over tells its model. A later write
/// nobody is named for then starts nothing, in either case.
///
/// The row makes that later write only after the named writer's turn has
/// run to its end. Made while that turn is on its way to its first
/// dispatch it is another scene, which this row does not state: the turn
/// can then be refused as stale and taken back (and is owed again), or
/// its preparation can be given up after the check, which leaves its
/// input to be abandoned and its start recorded as ended incomplete.
///
/// The write behind the running turn makes the turn's stored projection
/// stale. The runtime stages the failed input again; that second stage is
/// no first dispatch, so its executor refuses it and takes no start back
/// (a started attention turn is taken back only on its first dispatch and
/// is never run again). The start stays recorded until the input is
/// abandoned, and is then recorded as ended incomplete.
#[tokio::test]
async fn a_write_behind_a_turn_that_ends_incomplete_owes_one_turn_only_to_a_named_other_writer() {
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-incomplete-behind", true).await;
    let (outsider, _outsider_session) = pursued.mob.spawn("outsider").await;
    for writer in Writer::ALL {
        let AtRest {
            member,
            session,
            goal,
            base,
        } = a_pursuer_at_rest(&pursued, writer.pursuer_name()).await;
        pursued.mob.fail_the_runs_of(&goal.attention.binding_id, 2);
        pursued.mob.gate.armed.store(true, Ordering::SeqCst);
        pursued
            .mob
            .revise(&goal.item.id, "revised by the host")
            .await;
        tokio::time::timeout(WAIT, pursued.mob.gate.entered.notified())
            .await
            .unwrap_or_else(|_| panic!("{writer:?}: the second turn is running"));
        pursued.mob.gate.armed.store(false, Ordering::SeqCst);
        let (record, starts, started_at) = weighing_row(&pursued, &goal).await;
        assert_eq!(
            (record, starts),
            (Record::Started, 2),
            "{writer:?}: the host's write started the second turn"
        );
        let turn = start_of(&goal, 2, started_at);

        // The writer writes while the turn runs.
        pursued
            .mob
            .revise_through(
                &writer.service(&pursued, &member, &outsider),
                &goal.item.id,
                "written while the turn runs",
            )
            .await;
        pursued.settled().await;
        let (record, starts, _) = weighing_row(&pursued, &goal).await;
        assert_eq!(
            (record, starts, pursued.mob.calls(&session)),
            (Record::Started, 2, base),
            "{writer:?}: a write behind a running turn starts nothing and leaves its start"
        );

        // The run fails, each time it is staged, and the input is abandoned.
        pursued.mob.gate.release.notify_one();
        let end = run_ended_without_completing(&pursued, &session, &turn).await;
        assert!(
            end.stage_attempts >= 1 && end.receipt_names_the_start,
            "{writer:?}: the turn's own input was staged and ended without completing: {end:?}"
        );

        // What the incomplete end leaves, with nothing further written.
        let owed = usize::from(writer.is_another_by_name());
        let left = if owed == 1 {
            the_owed_turn_comes(&pursued, &goal, &session, base + 1, writer).await;
            assert_eq!(
                pursued
                    .mob
                    .last_started_turn(&session)
                    .and_then(|started| started.earlier_incomplete_end_starts()),
                Some(2),
                "{writer:?}: the turn that follows carries the count of the start that ended \
                 incomplete"
            );
            pursued.no_start_outstanding().await;
            (Record::Weighed, 3)
        } else {
            record_reads(
                &pursued,
                &goal,
                Record::EndedIncomplete,
                &format!("{writer:?}: the start is recorded as ended incomplete"),
            )
            .await;
            (Record::EndedIncomplete, 2)
        };
        let (record, starts, _) = weighing_row(&pursued, &goal).await;
        assert_eq!(
            (record, starts, pursued.mob.calls(&session)),
            (left.0, left.1, base + owed),
            "{writer:?}: only a write of a named writer other than the pursuer, made behind \
             the turn, owes a turn after its incomplete end, and it owes one"
        );

        // A later write nobody is named for starts nothing more.
        pursued
            .mob
            .revise(&goal.item.id, "a later write nobody is named for")
            .await;
        pursued.settled().await;
        pursued.settled().await;
        let (record, starts, _) = weighing_row(&pursued, &goal).await;
        assert_eq!(
            (record, starts, pursued.mob.calls(&session)),
            (left.0, left.1, base + owed),
            "{writer:?}: a later write nobody is named for starts nothing and leaves the record"
        );
    }
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A WRITE AFTER AN INCOMPLETE END, for each of the four writers. The
/// pursuer's second turn fails each time the runtime stages it and its
/// input is abandoned. The pursuit is told of the turn's end once the
/// runtime holds the input's terminal: it reads that run, and the
/// WorkGraph records the start as ended incomplete, with nothing further
/// written by anybody. A write nobody is named for starts nothing then.
/// Then the writer writes.
///
/// A write nobody is named for and the pursuer's own write start nothing:
/// the record still reads "ended incomplete" and the member is not called.
/// Another member's own tool write and a host operator's write each start
/// one turn, which carries the count of the start that ended incomplete,
/// and that turn runs to its end. It is one turn: the incomplete end is
/// not acknowledged by it, so the record, which reads "weighed" again,
/// still takes no mark that names nobody, and a further write nobody is
/// named for starts nothing.
#[tokio::test]
async fn a_write_after_an_incomplete_end_owes_one_turn_only_to_a_named_other_writer() {
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-incomplete-after", true).await;
    let (outsider, _outsider_session) = pursued.mob.spawn("outsider").await;
    for writer in Writer::ALL {
        let AtRest {
            member,
            session,
            goal,
            base,
        } = a_pursuer_at_rest(&pursued, writer.pursuer_name()).await;
        pursued.mob.fail_the_runs_of(&goal.attention.binding_id, 2);
        pursued
            .mob
            .revise(&goal.item.id, "revised by the host")
            .await;
        tokio::time::timeout(WAIT, async {
            while weighing_row(&pursued, &goal).await.1 < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{writer:?}: the host's write starts the second turn"));
        let (_, _, started_at) = weighing_row(&pursued, &goal).await;
        let turn = start_of(&goal, 2, started_at);
        let end = run_ended_without_completing(&pursued, &session, &turn).await;
        assert!(
            end.stage_attempts >= 1 && end.receipt_names_the_start,
            "{writer:?}: the turn's own input was staged and ended without completing: {end:?}"
        );

        // Nothing more is written: the pursuit is told of the turn's end
        // once the runtime holds the input's terminal, reads the run and
        // offers its end.
        record_reads(
            &pursued,
            &goal,
            Record::EndedIncomplete,
            &format!(
                "{writer:?}: the start is recorded as ended incomplete at the turn's end, \
                 with no further write"
            ),
        )
        .await;
        // A write nobody is named for starts nothing.
        pursued
            .mob
            .revise(&goal.item.id, "a later write nobody is named for")
            .await;
        pursued.settled().await;
        pursued.settled().await;
        assert_eq!(
            (
                weighing_row(&pursued, &goal).await.0,
                weighing_row(&pursued, &goal).await.1,
                pursued.mob.calls(&session)
            ),
            (Record::EndedIncomplete, 2, base),
            "{writer:?}: a write nobody is named for starts nothing after the incomplete end"
        );

        // The writer writes.
        pursued
            .mob
            .revise_through(
                &writer.service(&pursued, &member, &outsider),
                &goal.item.id,
                "written after the incomplete end",
            )
            .await;
        let owed = usize::from(writer.is_another_by_name());
        if owed == 1 {
            the_owed_turn_comes(&pursued, &goal, &session, base + 1, writer).await;
        }
        pursued.settled().await;
        pursued.settled().await;
        assert_eq!(
            pursued.mob.calls(&session),
            base + owed,
            "{writer:?}: only a write of a named writer other than the pursuer owes a turn \
             after the incomplete end, and it owes one"
        );
        if owed == 1 {
            assert_eq!(
                pursued
                    .mob
                    .last_started_turn(&session)
                    .and_then(|started| started.earlier_incomplete_end_starts()),
                Some(2),
                "{writer:?}: the turn that follows carries the count of the start that ended \
                 incomplete"
            );
            pursued.no_start_outstanding().await;
            let (record, starts, _) = weighing_row(&pursued, &goal).await;
            assert_eq!(
                (record, starts, pursued.mob.calls(&session)),
                (Record::Weighed, 3, base + 1),
                "{writer:?}: the one turn ran to its end, and it was one"
            );
            // The incomplete end is still unacknowledged: a further write
            // nobody is named for starts nothing.
            pursued
                .mob
                .revise(&goal.item.id, "one more write nobody is named for")
                .await;
            pursued.settled().await;
            pursued.settled().await;
            let (_, starts, _) = weighing_row(&pursued, &goal).await;
            assert_eq!(
                (starts, pursued.mob.calls(&session)),
                (3, base + 1),
                "{writer:?}: the named write owed one turn, and a write nobody is named for \
                 owes none after it"
            );
        } else {
            let (record, starts, _) = weighing_row(&pursued, &goal).await;
            assert_eq!(
                (record, starts),
                (Record::EndedIncomplete, 2),
                "{writer:?}: the record is as the incomplete end left it"
            );
        }
    }
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// The count of the latest start of the goal's binding that ended
/// incomplete, as the goal status read shows it: `0` for none.
async fn incomplete_end_starts(pursued: &Pursued, goal: &meerkat::GoalCreateResult) -> u64 {
    let read = pursued
        .mob
        .workgraph
        .goal_attention_status(meerkat::GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
        .attention_weighing;
    match read {
        Some(meerkat::AttentionWeighingView::Row {
            incomplete_end_starts,
            ..
        }) => incomplete_end_starts,
        other => panic!("expected the binding's row, got {other:?}"),
    }
}

/// A WRITE THAT RACES A STARTED TURN TO ITS FIRST DISPATCH, round after
/// round. A host write owes the pursuer a turn; the start is recorded and
/// the turn is handed over. Once the record reads "started" the host
/// writes the item once more, at once or a few milliseconds later. The row
/// does not control where that write lands, and it lands in one of three
/// places:
///
/// - before the executor's check of the turn's first dispatch: the check
///   refuses the turn as stale and the start is taken back;
/// - between that check and the preparation of the turn's overlay: the
///   preparation finds the checked projection stale, and the start is
///   taken back as for the check's own refusal;
/// - after the preparation: the turn runs under the projection it was
///   started with, and the later write waits behind it.
///
/// In each place the later write is owed its turn and gets it. Round after
/// round the row reads that the member's last turn ran under the item as
/// last written, that the record reads "weighed" at that revision, that
/// three starts are counted (the goal's, the first write's and one for
/// the write that raced), that no incomplete end is recorded, and that the
/// member was called once or twice: once when the first write's start was
/// taken back, twice when its turn ran.
///
/// This row is the witness of the second place. Before a preparation that
/// fails as stale took the start back, a write that landed there left the
/// turn given up after its check with nothing taken back: its input was
/// staged again, refused as no first dispatch and abandoned at the attempt
/// cap, and the start was recorded as ended incomplete with no request
/// sent. The row failed on that tree.
#[tokio::test]
async fn a_write_that_races_a_started_turn_to_its_first_dispatch_ends_no_start_incomplete() {
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-race-to-the-first-dispatch", true).await;
    let mut taken_back = 0_usize;
    let mut ran = 0_usize;
    for (round, delay_ms) in [0_u64, 0, 0, 1, 1, 2, 3, 5, 8, 13].into_iter().enumerate() {
        let AtRest {
            session,
            goal,
            base,
            ..
        } = a_pursuer_at_rest(&pursued, &format!("racer-{round}")).await;

        pursued.mob.revise(&goal.item.id, "the first write").await;
        tokio::time::timeout(WAIT, async {
            while weighing_row(&pursued, &goal).await.1 < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("round {round}: the first write starts the second turn"));
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        pursued
            .mob
            .revise(&goal.item.id, "the write that races")
            .await;
        let written = pursued
            .mob
            .workgraph
            .get(None, None, goal.item.id.clone())
            .await
            .expect("read the item")
            .revision;

        // The later write's turn comes, wherever the write landed.
        let settled = tokio::time::timeout(WAIT, async {
            loop {
                let (record, starts, at) = weighing_row(&pursued, &goal).await;
                if record == Record::Weighed && starts == 3 && at == written {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            settled.is_ok(),
            "round {round} (the racing write {delay_ms} ms after the start was recorded): the \
             later write's turn did not run to its end: the record reads {:?} with the item at \
             revision {written}, the count of an incomplete end is {}, and the member was \
             called {} time(s) since the first write",
            weighing_row(&pursued, &goal).await,
            incomplete_end_starts(&pursued, &goal).await,
            pursued.mob.calls(&session) - base
        );
        pursued.settled().await;
        pursued.no_start_outstanding().await;

        let calls = pursued.mob.calls(&session) - base;
        assert!(
            calls == 1 || calls == 2,
            "round {round}: the member is called once when the first write's start was taken \
             back and twice when its turn ran, never more: {calls}"
        );
        assert_eq!(
            pursued.mob.last_projection(&session),
            Some(pursued.mob.projection(&goal).await),
            "round {round}: the member's last turn ran under the item as last written"
        );
        assert_eq!(
            (
                weighing_row(&pursued, &goal).await,
                incomplete_end_starts(&pursued, &goal).await
            ),
            ((Record::Weighed, 3, written), 0),
            "round {round}: the record reads weighed at the item's revision under three starts, \
             and no start ended incomplete"
        );
        if calls == 1 {
            taken_back += 1;
        } else {
            ran += 1;
        }
    }
    eprintln!(
        "rounds in which the first write's start was taken back: {taken_back}; rounds in which \
         its turn ran before the later write's: {ran}"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A member whose goal owes it the first turn, on a mob that is stopped
/// and that no pursuit is attached to yet: what a launch holds when it
/// resumes a stopped mob, before it binds its pursuit and before it lifts
/// the mob.
struct OwedOnAStoppedMob {
    pursued: Pursued,
    mob_id: crate::ids::MobId,
    session: SessionId,
    goal: meerkat::GoalCreateResult,
    /// The member's model calls so far.
    base: usize,
    /// The binding's record before anything was asked.
    before: (meerkat::AttentionWeighingRecordValue, u64, u64),
}

async fn a_turn_owed_on_a_stopped_mob(label: &str) -> OwedOnAStoppedMob {
    let pursued = Pursued::new(label, false).await;
    let mob_id = pursued.mob.handle.mob_id().clone();
    let (member, session) = pursued.mob.spawn("owner").await;
    let base = pursued.mob.calls(&session);
    let goal = pursued
        .mob
        .goal("bound before the stop", pursued.mob.owner_target(&member))
        .await;
    let before = weighing_row(&pursued, &goal).await;
    tokio::time::timeout(WAIT, pursued.mob.handle.stop())
        .await
        .expect("the stop answers in time")
        .expect("stop the mob");
    OwedOnAStoppedMob {
        pursued,
        mob_id,
        session,
        goal,
        base,
        before,
    }
}

impl OwedOnAStoppedMob {
    async fn lift(&self) {
        tokio::time::timeout(WAIT, self.pursued.mob.handle.resume())
            .await
            .expect("the resume answers in time")
            .expect("resume the mob");
    }

    /// Nothing was asked: no pass is kept, the read says none began, the
    /// record is as it was and the member was not called.
    async fn nothing_was_asked(&self, why: &str) {
        use meerkat::{AttentionStartPass, AttentionStartPassNotRunReason};

        assert_eq!(
            (
                self.pursued.pursuit.host_start_pass(&self.mob_id),
                start_pass_read(&self.pursued, &self.goal).await
            ),
            (
                None,
                AttentionStartPass::NotRun {
                    reason: AttentionStartPassNotRunReason::NoPassBegan
                }
            ),
            "{why}: no pass began"
        );
        assert_eq!(
            (
                weighing_row(&self.pursued, &self.goal).await,
                self.pursued.mob.calls(&self.session)
            ),
            (self.before, self.base),
            "{why}: the record is as it was, with no start, and the member was not called"
        );
    }

    /// The pass that began once the mob ran recorded the goal's one start
    /// and handed it over, and the member took that one turn.
    async fn the_one_turn_was_taken(&self, why: &str) {
        use meerkat::AttentionWeighingRecordValue as Record;

        self.pursued
            .mob
            .wait_calls(&self.session, self.base + 1)
            .await;
        let pass = complete_pass(&self.pursued, None).await;
        self.pursued.settled().await;
        self.pursued.settled().await;
        self.pursued.no_start_outstanding().await;
        assert_eq!(
            self.pursued
                .pursuit
                .host_start_pass(&self.mob_id)
                .and_then(|newest| {
                    newest
                        .bindings
                        .iter()
                        .find(|asked| asked.binding_id == self.goal.attention.binding_id)
                        .map(|asked| (newest.pass_id == pass.pass_id, asked.decision.clone()))
                }),
            Some((
                true,
                meerkat::AttentionStartPassDecision::HandedOver { starts: 1 }
            )),
            "{why}: one pass began once the mob ran, and it recorded the one start and handed \
             it over"
        );
        let written = self
            .pursued
            .mob
            .workgraph
            .get(None, None, self.goal.item.id.clone())
            .await
            .expect("read the item")
            .revision;
        assert_eq!(
            (
                weighing_row(&self.pursued, &self.goal).await,
                self.pursued.mob.calls(&self.session)
            ),
            ((Record::Weighed, 1, written), self.base + 1),
            "{why}: the member takes the one turn that is owed"
        );
        assert_eq!(
            self.pursued.mob.last_projection(&self.session),
            Some(self.pursued.mob.projection(&self.goal).await),
            "{why}: that turn runs under the item as last written"
        );
    }
}

/// A PURSUIT BOUND TO A MOB THAT DOES NOT RUN ASKS NOTHING UNTIL IT RUNS.
/// A goal the host made while no pursuit was attached owes its member the
/// first turn. The mob is stopped, and the pursuit is attached to it then:
/// a host start for a mob whose lift is still owed, as a launch makes it
/// that resumes a stopped mob and lifts it only once the owners of its
/// continuity are registered. A stopped mob takes no turn. So the pursuit
/// asks nothing: no pass begins, no start is recorded and nothing is
/// handed over, and a write the host makes meanwhile commits and waits in
/// the pursuit's line. When the mob runs again the pass asks, the one
/// start is recorded and handed over, and the member takes its one turn,
/// under the item as last written.
///
/// Asked while the mob was stopped, the start entry recorded the start,
/// and the mob refused its hand-over as an invalid transition: a failure,
/// which left the record "started" with nothing in the member's session,
/// and no turn after the mob ran again.
#[tokio::test]
async fn a_pursuit_bound_to_a_mob_that_does_not_run_asks_nothing_until_it_runs() {
    let owed = a_turn_owed_on_a_stopped_mob("pursuit-bound-while-stopped").await;
    owed.pursued.attach();
    owed.pursued
        .mob
        .revise(&owed.goal.item.id, "written while the mob is stopped")
        .await;
    // The sentinel is a member of the stopped mob, so nothing can be
    // settled through it here: the row gives a pursuit that would ask the
    // time to do so.
    tokio::time::sleep(Duration::from_millis(500)).await;
    owed.nothing_was_asked("while the mob does not run").await;

    owed.lift().await;
    owed.the_one_turn_was_taken("once the mob runs").await;
    owed.pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// NO WAKE IS LOST BETWEEN THE BIND AND THE LIFT. The mob is lifted right
/// after the pursuit is bound, before the pursuit's task has looked at the
/// mob's phase or while it does. The pursuit reads the phase when it
/// begins to wait and again at each change, so whichever comes first, the
/// pass begins once and the member takes its one turn.
#[tokio::test]
async fn a_mob_lifted_right_after_the_bind_gets_its_one_pass() {
    let owed = a_turn_owed_on_a_stopped_mob("pursuit-lifted-at-the-bind").await;
    owed.pursued.attach();
    owed.lift().await;
    owed.the_one_turn_was_taken("a mob lifted right after the bind")
        .await;
    owed.pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// Unbound notices belong to no actor. Binding accounts for the backlog
/// before returning, and later writes take their guards at enqueue. A
/// stopped mob cannot process either write; forgetting it discards both.
#[tokio::test]
async fn queued_pursuit_writes_hold_guards_until_the_pursuit_is_forgotten() {
    let owed = a_turn_owed_on_a_stopped_mob("pursuit-queued-guards").await;
    let mob = &owed.pursued.mob;
    let guards = &mob.handle.work_guards;
    let pending = || {
        guards
            .open_labels()
            .into_iter()
            .filter(|label| *label == "workgraph_pursuit_notice")
            .count()
    };
    let lost = guards.lost();
    let opening = owed
        .pursued
        .pursuit
        .open(&owed.mob_id)
        .expect("open pursuit");
    mob.revise(&owed.goal.item.id, "before bind").await;
    assert_eq!(pending(), 0);
    opening.bind(&mob.handle).expect("bind stopped mob");
    assert_eq!(pending(), 1, "the queued write belongs to the bound mob");
    mob.revise(&owed.goal.item.id, "after bind").await;
    assert_eq!(
        pending(),
        2,
        "the observer accounts for the write before it returns"
    );
    owed.pursued.pursuit.forget(&owed.mob_id);
    tokio::time::timeout(WAIT, async {
        while pending() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("forget releases both queued writes");
    assert_eq!(guards.lost(), lost, "discarded notices are not lost work");
    mob.handle.shutdown().await.expect("shutdown");
}

/// A PURSUIT THAT THE HOST FORGOT WHILE ITS MOB DID NOT RUN BEGINS NO PASS.
/// The pursuit is bound to the stopped mob and waits. The host then
/// forgets the mob, so that pursuit speaks for it no more. When the mob
/// runs afterwards, the phase's change wakes nothing into a pass: none
/// begins, no start is recorded and the member is not called. A wake by
/// the mob's phase alone admits no pass.
#[tokio::test]
async fn a_pursuit_forgotten_while_its_mob_does_not_run_begins_no_pass() {
    let owed = a_turn_owed_on_a_stopped_mob("pursuit-forgotten-while-stopped").await;
    owed.pursued.attach();
    owed.pursued.pursuit.forget(&owed.mob_id);
    owed.lift().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    owed.nothing_was_asked("a pursuit the host forgot").await;
    owed.pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A PURSUIT THAT WAS REPLACED WHILE ITS MOB DID NOT RUN BEGINS NO PASS.
/// The pursuit is bound to the stopped mob and waits; the mob is attached
/// again, which replaces it. When the mob runs, one pass begins, the later
/// bind's: it records the one start and hands it over, and it stays the
/// mob's newest pass with that answer. A pass of the replaced pursuit
/// would have been answered that the start is outstanding.
#[tokio::test]
async fn a_pursuit_replaced_while_its_mob_does_not_run_begins_no_pass() {
    let owed = a_turn_owed_on_a_stopped_mob("pursuit-replaced-while-stopped").await;
    owed.pursued.attach();
    owed.pursued.attach();
    tokio::time::sleep(Duration::from_millis(200)).await;
    owed.nothing_was_asked("while the mob does not run").await;
    owed.lift().await;
    owed.the_one_turn_was_taken("the later bind").await;
    owed.pursued.mob.handle.shutdown().await.expect("shutdown");
}

/// A PURSUIT WHOSE MOB ENDS WHILE IT DOES NOT RUN BEGINS NO PASS. The
/// pursuit is bound to the stopped mob and waits; the mob is then shut
/// down, which closes its admission for good. Nothing is asked: no pass
/// begins and no start is recorded for a mob that will take no turn.
#[tokio::test]
async fn a_pursuit_whose_mob_ends_while_it_does_not_run_begins_no_pass() {
    let owed = a_turn_owed_on_a_stopped_mob("pursuit-ended-while-stopped").await;
    owed.pursued.attach();
    owed.pursued.mob.handle.shutdown().await.expect("shutdown");
    tokio::time::sleep(Duration::from_millis(500)).await;
    owed.nothing_was_asked("a mob that ended while it did not run")
        .await;
}

/// A MOB THAT STOPS AND RUNS AGAIN UNDER ONE BOUND PURSUIT, in one process.
/// The pursuer's goal took its first turn and the pursuit's pass is on
/// record. The mob is stopped. A write a host operator makes then commits
/// and is told to the pursuit, which asks nothing for a mob that does not
/// run:
/// the store marked the record unweighed inside the write, so a turn is
/// owed for it, and no start stands. When the mob runs again
/// the pursuit goes on with what it was told: the write gets its one turn,
/// under the item as written. No second pass is made (the mob's newest
/// pass is the one from the bind), nothing told meanwhile is lost, and the
/// member is called once.
///
/// Asked while the mob was stopped, the start entry recorded a start for
/// the write, the mob refused its hand-over as an invalid transition, and
/// the record stayed "started" with no turn after the mob ran again.
#[tokio::test]
async fn a_mob_that_stops_and_runs_again_under_a_bound_pursuit_loses_nothing_and_gets_no_second_pass()
 {
    use meerkat::AttentionWeighingRecordValue as Record;

    let pursued = Pursued::new("pursuit-stopped-and-resumed", true).await;
    let mob_id = pursued.mob.handle.mob_id().clone();
    let AtRest {
        session,
        goal,
        base,
        ..
    } = a_pursuer_at_rest(&pursued, "owner").await;
    let pass_at_the_bind = complete_pass(&pursued, None).await.pass_id;
    let at_rest = weighing_row(&pursued, &goal).await;
    assert_eq!(
        (at_rest.0, at_rest.1),
        (Record::Weighed, 1),
        "the goal's first turn is over"
    );

    tokio::time::timeout(WAIT, pursued.mob.handle.stop())
        .await
        .expect("the stop answers in time")
        .expect("stop the mob");
    // Written by an operator the host named: a write that names its
    // writer carries a mark, and the store marks the record inside the
    // write. A write through the host's own value names nobody and marks
    // nothing.
    let operator = pursued.mob.workgraph.clone().with_commit_origin(
        meerkat::WorkGraphCommitOrigin::Operator {
            principal: "pursuit-rows-operator".to_string(),
        },
    );
    pursued
        .mob
        .revise_through(&operator, &goal.item.id, "written while the mob is stopped")
        .await;
    // The sentinel is a member of the stopped mob, so nothing can be
    // settled through it here: the row gives a pursuit that would ask the
    // time to do so.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let while_stopped = weighing_row(&pursued, &goal).await;
    assert_eq!(
        (
            (while_stopped.0, while_stopped.1),
            pursued.mob.calls(&session)
        ),
        ((Record::NeverWeighed, at_rest.1), base),
        "nothing is asked while the mob does not run: the write's own mark stands on the \
         record (a turn is owed for it), no start is recorded and the member is not called: \
         {while_stopped:?}"
    );

    tokio::time::timeout(WAIT, pursued.mob.handle.resume())
        .await
        .expect("the resume answers in time")
        .expect("resume the mob");
    pursued.mob.wait_calls(&session, base + 1).await;
    pursued.settled().await;
    pursued.settled().await;
    pursued.no_start_outstanding().await;
    let written = pursued
        .mob
        .workgraph
        .get(None, None, goal.item.id.clone())
        .await
        .expect("read the item")
        .revision;
    assert_eq!(
        (
            weighing_row(&pursued, &goal).await,
            pursued.mob.calls(&session)
        ),
        ((Record::Weighed, 2, written), base + 1),
        "the write told while the mob was stopped gets its one turn once the mob runs, and \
         one only"
    );
    assert_eq!(
        pursued.mob.last_projection(&session),
        Some(pursued.mob.projection(&goal).await),
        "that turn runs under the item as written"
    );
    assert_eq!(
        pursued
            .pursuit
            .host_start_pass(&mob_id)
            .map(|pass| pass.pass_id),
        Some(pass_at_the_bind),
        "no second pass is made when the mob runs again: its newest pass is the bind's"
    );
    pursued.mob.handle.shutdown().await.expect("shutdown");
}

// ---- A member's WorkGraph call and the host's answer about its session ----

/// The host's answer about a session, which a row can hold. A read of the
/// session that does not come back looks like this to a WorkGraph tool call
/// that waits for it. It counts the questions it was asked, held or not.
struct HeldAnswer {
    held: tokio::sync::watch::Sender<bool>,
    asked: std::sync::atomic::AtomicUsize,
}

impl HeldAnswer {
    fn new() -> Arc<Self> {
        let (held, _) = tokio::sync::watch::channel(false);
        Arc::new(Self {
            held,
            asked: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// From now on no question is answered.
    fn hold(&self) {
        self.held.send_replace(true);
    }

    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// One question: counted, and answered only while nothing is held.
    async fn asked_once(&self) {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut held = self.held.subscribe();
        while *held.borrow_and_update() {
            if held.changed().await.is_err() {
                return;
            }
        }
    }
}

/// A host's resolver that names no member for any session, and can be held.
/// A call bound by its answer is bound as the session itself.
#[async_trait]
impl meerkat::AttentionTargetRealmResolver for HeldAnswer {
    async fn member_owner_key_for_session(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<meerkat::WorkOwnerKey>, meerkat::WorkGraphError> {
        self.asked_once().await;
        Ok(None)
    }
}

/// A session service of which only the read of a session is used: it can
/// be held, and it knows no session.
struct HeldSessionReads {
    answer: Arc<HeldAnswer>,
}

fn held_session_reads_unused() -> SessionError {
    SessionError::Unsupported("held session reads fixture".into())
}

#[async_trait]
impl SessionService for HeldSessionReads {
    async fn create_session(&self, _req: CreateSessionRequest) -> Result<RunResult, SessionError> {
        Err(held_session_reads_unused())
    }

    async fn start_turn(
        &self,
        _id: &SessionId,
        _req: meerkat_core::service::StartTurnRequest,
    ) -> Result<RunResult, SessionError> {
        Err(held_session_reads_unused())
    }

    async fn interrupt(&self, _id: &SessionId) -> Result<(), SessionError> {
        Err(held_session_reads_unused())
    }

    async fn read(
        &self,
        id: &SessionId,
    ) -> Result<meerkat_core::service::SessionView, SessionError> {
        self.answer.asked_once().await;
        Err(SessionError::NotFound { id: id.clone() })
    }

    async fn list(
        &self,
        _query: meerkat_core::service::SessionQuery,
    ) -> Result<Vec<meerkat_core::service::SessionSummary>, SessionError> {
        Err(held_session_reads_unused())
    }

    async fn archive(&self, _id: &SessionId) -> Result<(), SessionError> {
        Err(held_session_reads_unused())
    }
}

/// A host's WorkGraph service over a store of its own, in `realm`.
fn member_caller_host(realm: &str) -> meerkat::WorkGraphService {
    meerkat::WorkGraphService::with_scope(
        Arc::new(meerkat::MemoryWorkGraphStore::new()),
        realm,
        meerkat::WorkNamespace::new("goals").expect("namespace"),
    )
}

/// The WorkGraph tools the build of the mob's newest member was given.
fn newest_members_tools(mob: &ProbeMob) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
    mob.kept_tools
        .lock()
        .expect("kept tools")
        .last()
        .cloned()
        .expect("the member's build was given WorkGraph tools")
}

/// One call of a member's WorkGraph tools, dispatched as the agent loop
/// dispatches it: with the member's session as the session of the call.
/// `None` when the call is not answered within two seconds.
async fn call_as_the_session(
    tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
    session: &SessionId,
    name: &str,
    args: serde_json::Value,
) -> Option<Result<serde_json::Value, String>> {
    let raw = RawValue::from_string(args.to_string()).expect("raw arguments");
    let context =
        meerkat_core::ToolDispatchContext::default().with_runtime_identity(session.clone(), None);
    let call = tools.dispatch_with_context(
        ToolCallView {
            id: "member-call",
            name,
            args: &raw,
        },
        &context,
    );
    match tokio::time::timeout(std::time::Duration::from_secs(2), call).await {
        Err(_) => None,
        Ok(Ok(outcome)) => Some(Ok(
            serde_json::from_str(&outcome.result.text_content()).expect("tool result json")
        )),
        Ok(Err(error)) => Some(Err(format!("{error:?}"))),
    }
}

/// The id and the revision of the item a write's answer names: its receipt,
/// or the whole item where the call asked for it.
fn written_item(answer: &serde_json::Value) -> (String, u64) {
    let item = if answer["receipt"].is_object() {
        &answer["receipt"]
    } else {
        &answer["item"]
    };
    (
        item["id"].as_str().expect("the item's id").to_string(),
        item["revision"].as_u64().expect("the item's revision"),
    )
}

/// A member's WorkGraph write does not wait for the host's answer about the
/// member's session. The member's tools are the member's own: the mob built
/// them for the member it seated, so whose call it is needs no question.
///
/// The host's resolver is held, as a read of the session is that does not
/// come back while the member's own run is in a lap. A read that does not
/// depend on its caller is answered all the same. So is the member's
/// write, within two seconds, and the host was asked nothing for either.
#[tokio::test]
async fn a_members_workgraph_write_does_not_wait_for_the_hosts_answer_about_its_session() {
    let answer = HeldAnswer::new();
    let host = member_caller_host("member-caller-held-realm")
        .with_attention_realm_resolver(answer.clone());
    let mob = ProbeMob::new("member-caller-held", &host).await;
    let (_member, session) = mob.spawn("writer").await;
    let tools = newest_members_tools(&mob);
    let made = call_as_the_session(
        &tools,
        &session,
        "workgraph_create",
        serde_json::json!({ "title": "made before the hold" }),
    )
    .await
    .expect("a create is answered while the host answers at once")
    .expect("the member creates an item");
    let (id, revision) = written_item(&made);

    answer.hold();
    let asked_before = answer.asked();
    let read = call_as_the_session(
        &tools,
        &session,
        "workgraph_get",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert!(
        matches!(read, Some(Ok(_))),
        "a read that does not depend on its caller is answered while the host's answer is \
         held: {read:?}"
    );
    let written = call_as_the_session(
        &tools,
        &session,
        "workgraph_update",
        serde_json::json!({
            "id": id,
            "expected_revision": revision,
            "title": "retitled during the hold",
        }),
    )
    .await;
    assert!(
        matches!(written, Some(Ok(_))),
        "a member's write is answered within two seconds while the host's answer about its \
         session is held: {written:?}"
    );
    assert_eq!(
        answer.asked(),
        asked_before,
        "the host is asked nothing about the session of a member's call"
    );
    mob.handle.shutdown().await.expect("shutdown");
}

/// The same on the path a deployment runs: the resolver is the one a mob
/// installs, which reads the session through the session service, and that
/// read is held. The member's write through the tools its build was given
/// is answered within two seconds, and the session was not read for it.
#[tokio::test]
async fn a_members_workgraph_write_does_not_wait_for_a_read_of_its_session() {
    let answer = HeldAnswer::new();
    let sessions: Arc<dyn meerkat_core::SessionService> = Arc::new(HeldSessionReads {
        answer: answer.clone(),
    });
    let host =
        member_caller_host("member-caller-read-realm").with_attention_realm_resolver(Arc::new(
            meerkat::surface::SessionServiceAttentionRealmResolver::new(sessions),
        ));
    let mob = ProbeMob::new("member-caller-read-held", &host).await;
    let (_member, session) = mob.spawn("writer").await;
    let tools = newest_members_tools(&mob);

    answer.hold();
    let asked_before = answer.asked();
    let written = call_as_the_session(
        &tools,
        &session,
        "workgraph_create",
        serde_json::json!({ "title": "made while the read is held" }),
    )
    .await;
    assert!(
        matches!(written, Some(Ok(_))),
        "a member's write is answered within two seconds while the read of its session is \
         held: {written:?}"
    );
    assert_eq!(
        answer.asked(),
        asked_before,
        "the member's session is not read for the member's call"
    );
    mob.handle.shutdown().await.expect("shutdown");
}

/// What a member's call is bound as is the member, whatever the host's
/// resolver would answer for its session. The resolver of this row names
/// no member for any session, so a call bound by its answer would be the
/// session's. The member's write names the member's key as its actor, and
/// the event feed without the caller's own events leaves that write out.
#[tokio::test]
async fn a_members_workgraph_write_names_the_member_whatever_the_host_answers_for_its_session() {
    let answer = HeldAnswer::new();
    let host = member_caller_host("member-caller-actor-realm")
        .with_attention_realm_resolver(answer.clone());
    let mob = ProbeMob::new("member-caller-actor", &host).await;
    let (member, session) = mob.spawn("writer").await;
    let tools = newest_members_tools(&mob);
    let members_key = serde_json::to_value(
        crate::lower_agent_identity_owner_key(mob.handle.mob_id(), &member)
            .expect("the member's key"),
    )
    .expect("owner key json");

    let made = call_as_the_session(
        &tools,
        &session,
        "workgraph_create",
        serde_json::json!({ "title": "made by the member" }),
    )
    .await
    .expect("the create is answered")
    .expect("the member creates an item");
    let (id, _revision) = written_item(&made);

    let feed = call_as_the_session(&tools, &session, "workgraph_events", serde_json::json!({}))
        .await
        .expect("the feed is answered")
        .expect("the member reads the feed");
    let actors: Vec<serde_json::Value> = feed["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| event["item_id"] == serde_json::json!(id))
        .map(|event| event["actor"].clone())
        .collect();
    assert_eq!(
        actors,
        vec![members_key],
        "the event of the member's write names the member's key as its actor: {feed}"
    );

    let without_own = call_as_the_session(
        &tools,
        &session,
        "workgraph_events",
        serde_json::json!({ "exclude_own": true }),
    )
    .await
    .expect("the feed is answered")
    .expect("the member reads the feed without its own events");
    let left: Vec<&serde_json::Value> = without_own["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| event["item_id"] == serde_json::json!(id))
        .collect();
    assert!(
        left.is_empty(),
        "the feed without the caller's own events leaves the member's write out: {left:?}"
    );
    assert_eq!(
        answer.asked(),
        0,
        "the host is asked nothing about the session of a member's call"
    );
    mob.handle.shutdown().await.expect("shutdown");
}

/// The key a member's call is bound as is the key the mob's own resolver
/// answers for the member's session, so no answer says anything else than
/// it did. The host of this row installs no resolver: the mob installs its
/// own, which reads the labels of the member's session, and nothing is
/// held. The event of the member's write names the member's key as its
/// actor, and the feed without the caller's own events leaves that write
/// out: what the rows above require of a call that asks no resolver.
#[tokio::test]
async fn a_members_workgraph_write_names_the_member_as_the_mobs_own_resolver_names_it() {
    let host = member_caller_host("member-caller-own-resolver-realm");
    let mob = ProbeMob::new("member-caller-own-resolver", &host).await;
    let (member, session) = mob.spawn("writer").await;
    let tools = newest_members_tools(&mob);
    let members_key = serde_json::to_value(
        crate::lower_agent_identity_owner_key(mob.handle.mob_id(), &member)
            .expect("the member's key"),
    )
    .expect("owner key json");

    let made = call_as_the_session(
        &tools,
        &session,
        "workgraph_create",
        serde_json::json!({ "title": "made by the member" }),
    )
    .await
    .expect("the create is answered")
    .expect("the member creates an item");
    let (id, _revision) = written_item(&made);

    let feed = call_as_the_session(&tools, &session, "workgraph_events", serde_json::json!({}))
        .await
        .expect("the feed is answered")
        .expect("the member reads the feed");
    let actors: Vec<serde_json::Value> = feed["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| event["item_id"] == serde_json::json!(id))
        .map(|event| event["actor"].clone())
        .collect();
    assert_eq!(
        actors,
        vec![members_key],
        "the event of the member's write names the member's key as its actor: {feed}"
    );

    let without_own = call_as_the_session(
        &tools,
        &session,
        "workgraph_events",
        serde_json::json!({ "exclude_own": true }),
    )
    .await
    .expect("the feed is answered")
    .expect("the member reads the feed without its own events");
    let left: Vec<&serde_json::Value> = without_own["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| event["item_id"] == serde_json::json!(id))
        .collect();
    assert!(
        left.is_empty(),
        "the feed without the caller's own events leaves the member's write out: {left:?}"
    );
    mob.handle.shutdown().await.expect("shutdown");
}

/// On a host that uses named audiences every answer depends on its caller,
/// the four item reads included, so each of them is bound to a caller too.
/// A member's read is bound as the member without a question about its
/// session: with the host's answer held, each of the four reads of two
/// members is answered within two seconds, and each is judged as the member
/// that asks. The member the host's source admits to the audience is given
/// the item kept for it; the other member is given nothing of it.
#[tokio::test]
async fn a_members_workgraph_reads_under_audiences_are_judged_as_the_member_without_a_question() {
    const TITLE: &str = "kept for the reviewers";
    let (host, _directories) = opted_in_host_service().await;
    host.store()
        .opt_into_named_audiences()
        .await
        .expect("enable audiences");
    let audience = meerkat::WorkAudience::new("reviewers").expect("valid audience");
    let membership = Arc::new(ReviewAudience {
        reader: Default::default(),
        audience: audience.clone(),
    });
    let answer = HeldAnswer::new();
    let host = host
        .with_audience_membership(membership.clone())
        .with_attention_realm_resolver(answer.clone());
    let mob = ProbeMob::new("member-caller-audience", &host).await;
    let (inside, inside_session) = mob.spawn("inside").await;
    let inside_tools = newest_members_tools(&mob);
    let (_outside, outside_session) = mob.spawn("outside").await;
    let outside_tools = newest_members_tools(&mob);
    *membership.reader.lock().expect("reader") = Some(
        crate::lower_agent_identity_owner_key(mob.handle.mob_id(), &inside).expect("member key"),
    );

    // The item is made while the host answers, and the host keeps it for
    // the audience.
    let made = call_as_the_session(
        &inside_tools,
        &inside_session,
        "workgraph_create",
        serde_json::json!({ "title": TITLE }),
    )
    .await
    .expect("a create is answered while the host answers at once")
    .expect("a member creates an item");
    let (id, revision) = written_item(&made);
    mob.workgraph
        .clone()
        .with_audience_grant(meerkat::WorkGraphAudienceGrant::host().assigning([audience.clone()]))
        .set_audience(
            None,
            None,
            meerkat::WorkItemId::new(id.clone()).expect("the item's id"),
            revision,
            Some(audience.clone()),
        )
        .await
        .expect("the host keeps the item for the audience");

    answer.hold();
    let asked_before = answer.asked();
    let reads = [
        ("workgraph_get", serde_json::json!({ "id": id })),
        ("workgraph_list", serde_json::json!({})),
        ("workgraph_ready", serde_json::json!({})),
        ("workgraph_snapshot", serde_json::json!({})),
    ];
    for (name, args) in &reads {
        let given = call_as_the_session(&inside_tools, &inside_session, name, args.clone()).await;
        let Some(Ok(given)) = given else {
            panic!(
                "{name} of the member in the audience is answered within two seconds while \
                 the host's answer about its session is held: {given:?}"
            );
        };
        assert!(
            given.to_string().contains(TITLE),
            "{name} gives the member in the audience the item kept for it: {given}"
        );
        let withheld =
            call_as_the_session(&outside_tools, &outside_session, name, args.clone()).await;
        let Some(withheld) = withheld else {
            panic!(
                "{name} of the member outside the audience is answered within two seconds \
                 while the host's answer about its session is held"
            );
        };
        assert!(
            !format!("{withheld:?}").contains(TITLE),
            "{name} gives the member outside the audience nothing of the item: {withheld:?}"
        );
    }
    assert_eq!(
        answer.asked(),
        asked_before,
        "the host is asked nothing about the session of a member's read"
    );
    mob.handle.shutdown().await.expect("shutdown");
}
