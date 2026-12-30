#![cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
//! A live member whose runtime scope the host store refused is reloaded,
//! retired and torn down once the store has recovered the scope, or can
//! recover it.
//!
//! The rows run a mob over a host store realm and the persistent session
//! service, in one process. The member is spawned and stays live. The host
//! then refuses the batch of one write to the member's runtime scope, after
//! the store's memory changed: the realm poisons that scope and its writer
//! keeps the fence. The writer then loses its fence and acquires it again
//! under the next token, and from then on the store recovers the scope at
//! the next call through the store that needs it.
//!
//! A member's own operation stands in its runtime's registry alone: the
//! store holds an operation only once some operation of the runtime has
//! ended. So every reload of such a member is asked to keep that operation.
//! The member's registration writes through a handle the store refuses from
//! the recovery on (and refuses while the scope is still poisoned), and the
//! reload takes the kept operation across in the process and writes nothing
//! of the registration it replaces. Before it did, each of these rows ended
//! at the store's refusal of that handle: no reload, retirement, shutdown or
//! destroy got such a member back or away.
//!
//! An operation the store holds ended cannot be kept. The reload verb
//! answers the runtime's refusal, which does not clear by asking again. The
//! retirement, the destroy and the shutdown take it as the word on the
//! operation and go on without it, so that such a member can still be torn
//! down.
//!
//! A stored operations row of another registration (it carries an epoch the
//! member's registration never had) takes no kept operation either, and the
//! reload verb answers that refusal too. The retirement, the destroy and the
//! shutdown take such a row as a restart of the process would: they reload
//! without the operation and end as they end for a member that needed no
//! reload. The registration built from such a row does not hold the member's
//! operation; the runtime records that on the registry the member's binding
//! names, and the mob reads it there, so a teardown asked again after any
//! stop goes through as well, whoever asked the reload that replaced the
//! registration. On a realm another writer committed in while this one was
//! stopped no row is adopted: the realm is lost, and each verb is refused.

use super::*;
use meerkat_core::host_store::{
    AcquireMode, CommitBatch, CommitId, FenceGrant, FenceTiming, FenceToken, HeadPage, HostStore,
    HostStoreError, Row, RowIndex, ScopeHead, ScopeKind, ScopeName, ScopeRef, VersionedHead,
};
use meerkat_core::ops_lifecycle::{
    OperationId, OperationKind, OperationLifecycleSnapshot, OperationResult, OperationSource,
    OperationSpec, OperationStatus, OpsLifecycleRegistry as _,
};
use meerkat_runtime::RuntimeStore as _;
use meerkat_runtime::input_state::InputLifecycleState;
use meerkat_runtime::store::InputStateRow;
use meerkat_runtime::store::spi::{SpiRealm, SpiRealmConfig, SpiRuntimeStore};

/// Bound on one step of a row: it only turns a hang into a failure.
const WAIT: Duration = Duration::from_mins(1);

/// How often a row asks the reload again while it is refused for now, and
/// how long it waits between two askings.
const RELOAD_ASKINGS: u32 = 20;
const RELOAD_ASKING_PAUSE: Duration = Duration::from_millis(100);

type Service = meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>;

/// Lose the first reply with either durable outcome. Retry and head
/// probes stay unavailable until the test lets the host answer again.
#[derive(Default)]
enum ReplyLoss {
    #[default]
    Off,
    Armed {
        apply: bool,
    },
    Hidden(CommitId),
    Recovered(CommitId),
}

impl ReplyLoss {
    fn intercept(&mut self, batch: &CommitBatch) -> Result<Option<bool>, HostStoreError> {
        match self {
            Self::Off => Ok(None),
            Self::Armed { apply } => {
                let apply = *apply;
                *self = Self::Hidden(batch.commit_id().clone());
                Ok(Some(apply))
            }
            Self::Hidden(id) if &*id == batch.commit_id() => {
                Err(HostStoreError::Unavailable("no retry reply".into()))
            }
            Self::Recovered(id) => {
                assert_ne!(
                    &*id,
                    batch.commit_id(),
                    "reconciliation resubmitted the batch"
                );
                Ok(None)
            }
            Self::Hidden(_) => Ok(None),
        }
    }
}

/// What a row makes the host do.
#[derive(Default)]
struct OutageControl {
    /// How many of the next commits the host refuses, applying nothing.
    refused_commits: AtomicUsize,
    reply_loss: std::sync::Mutex<ReplyLoss>,
    /// The next renew never answers.
    hang_next_renew: AtomicBool,
    /// Every acquire answers `Unavailable`.
    acquires_fail: AtomicBool,
}

/// The reference in-memory host store, on a 1 s renew interval and a 30 s
/// lease, whose commits, renews and acquires follow `control`. The lease is
/// long so that a renew a loaded machine delays does not end it: a row ends
/// the writer's lease itself, once, where it says so.
struct OutageHost {
    inner: meerkat_store_conformance::InMemoryHostStore,
    control: Arc<OutageControl>,
}

#[async_trait]
impl HostStore for OutageHost {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        if self.control.acquires_fail.load(Ordering::SeqCst) {
            return Err(HostStoreError::Unavailable(
                "the row stops the acquires".to_string(),
            ));
        }
        self.inner.acquire_fence(mode).await
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        if self.control.hang_next_renew.swap(false, Ordering::SeqCst) {
            // The realm's renew timeout gives up on this renew.
            std::future::pending::<()>().await;
        }
        self.inner.renew_fence(token).await
    }

    fn fence_timing(&self) -> FenceTiming {
        self.inner.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        if matches!(
            *self.control.reply_loss.lock().expect("reply state"),
            ReplyLoss::Hidden(_)
        ) {
            return Err(HostStoreError::Unavailable("no head reply".into()));
        }
        self.inner.load_head(scope).await
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        self.inner.list_heads(kind, after, limit).await
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        self.inner.read_rows(scope, from, limit).await
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        let interrupted = self
            .control
            .reply_loss
            .lock()
            .expect("reply state")
            .intercept(batch)?;
        if let Some(apply) = interrupted {
            if apply {
                self.inner.commit(batch).await?;
            }
            return Err(HostStoreError::Indeterminate("commit reply lost".into()));
        }
        let refused = self
            .control
            .refused_commits
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if refused {
            return Err(HostStoreError::Invalid(
                "the row refuses this batch".to_string(),
            ));
        }
        self.inner.commit(batch).await
    }
}

/// The host store as another writer reaches it: past the row's control of
/// this writer's acquires, renews and commits.
struct AnotherWriter(Arc<OutageHost>);

#[async_trait]
impl HostStore for AnotherWriter {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        self.0.inner.acquire_fence(mode).await
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.0.inner.renew_fence(token).await
    }

    fn fence_timing(&self) -> FenceTiming {
        self.0.inner.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        self.0.inner.load_head(scope).await
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        self.0.inner.list_heads(kind, after, limit).await
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        self.0.inner.read_rows(scope, from, limit).await
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        self.0.inner.commit(batch).await
    }
}

/// A teardown verb of a row.
#[derive(Debug, Clone, Copy)]
enum Teardown {
    Retirement,
    Destroy,
    Shutdown,
}

/// What the store holds for a member's runtime once a teardown is over:
/// whether an operations row stands, and the stored lifecycle state.
type StoredEnd = (bool, Option<String>);

/// A second member of a row's mob.
struct SecondMember {
    identity: AgentIdentity,
    session_id: SessionId,
    runtime_id: meerkat_runtime::LogicalRuntimeId,
}

/// Answers every request with text.
struct AnsweringClient;

#[async_trait]
impl meerkat_client::LlmClient for AnsweringClient {
    fn project_replay_messages(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        Box::pin(async_stream::try_stream! {
            yield meerkat_client::LlmEvent::TextDelta {
                delta: "answered".to_string(),
                meta: None,
            };
            yield meerkat_client::LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI,
                    &request.model,
                    Usage::default(),
                ),
            };
            yield meerkat_client::LlmEvent::Done {
                outcome: meerkat_client::LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            };
        })
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// A mob over a host store realm with one live member.
struct Rig {
    control: Arc<OutageControl>,
    host: Arc<OutageHost>,
    realm: Arc<SpiRealm>,
    store: Arc<SpiRuntimeStore>,
    /// The runtime owner the mob's members are registered on.
    machine: Arc<meerkat_runtime::MeerkatMachine>,
    handle: MobHandle,
    identity: AgentIdentity,
    session_id: SessionId,
    runtime_id: meerkat_runtime::LogicalRuntimeId,
    /// The fixture's storage stays for the whole row.
    _root: tempfile::TempDir,
}

impl Rig {
    async fn open() -> Self {
        Self::with_commit_budget(SpiRealmConfig::default().commit_retry_budget).await
    }

    async fn with_commit_budget(commit_retry_budget: Duration) -> Self {
        let root = tempfile::Builder::new()
            .prefix("meerkat-reload-after-recovery-")
            .tempdir()
            .expect("fixture storage in the system temp dir");
        let root_path = root.path().canonicalize().expect("absolute fixture root");
        for directory in ["config", "runtime", "project", "context"] {
            std::fs::create_dir_all(root_path.join(directory)).expect("fixture root");
        }
        let control = Arc::new(OutageControl::default());
        let host = Arc::new(OutageHost {
            inner: meerkat_store_conformance::InMemoryHostStore::with_fence_timing(
                FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(30))
                    .expect("a 1 s renew interval on a 30 s lease"),
            ),
            control: Arc::clone(&control),
        });
        let realm = SpiRealm::open(
            Arc::clone(&host) as Arc<dyn HostStore>,
            SpiRealmConfig {
                renew_timeout: Duration::from_secs(1),
                commit_retry_budget,
                ..SpiRealmConfig::default()
            },
        )
        .await
        .expect("the realm opens");
        let store = Arc::new(
            SpiRuntimeStore::open(Arc::clone(&realm))
                .await
                .expect("the runtime store opens"),
        );
        let client = Arc::new(AnsweringClient);
        let factory = meerkat::AgentFactory::new(root_path.join("factory-store"))
            .user_config_root(root_path.join("config"))
            .runtime_root(root_path.join("runtime"))
            .project_root(root_path.join("project"))
            .context_root(root_path.join("context"))
            .builtins(false)
            .comms(false);
        let mut config = meerkat::Config::default();
        config.agent.model = "gpt-5.5".to_string();
        let mut builder = meerkat::FactoryAgentBuilder::new(factory, config);
        builder.default_llm_client = Some(client.clone());
        let service = Arc::new(Service::new(
            builder,
            16,
            Arc::new(MemoryStore::new()),
            Arc::clone(&store) as Arc<dyn meerkat_runtime::RuntimeStore>,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        ));
        let mut definition = with_unique_mob_id(sample_definition(), "reload-after-recovery");
        let lead = definition
            .profiles
            .get_mut(&ProfileName::from("lead"))
            .and_then(ProfileBinding::as_inline_mut)
            .expect("inline lead");
        lead.model = "gpt-5.5".to_string();
        lead.runtime_mode = crate::MobRuntimeMode::TurnDriven;
        let handle = MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(service.clone())
            .with_default_llm_client(client)
            .create()
            .await
            .expect("create the mob");
        let machine = service
            .acquire_canonical_runtime_adapter(None)
            .expect("the service's runtime owner");
        let identity = AgentIdentity::from(format!("reloaded-{}", Uuid::new_v4().simple()));
        handle
            .spawn_spec(SpawnMemberSpec::new("lead", identity.clone()))
            .await
            .expect("spawn the member");
        let session_id = handle
            .resolve_bridge_session_id(&identity)
            .await
            .expect("a session-backed member");
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        Self {
            control,
            host,
            realm,
            store,
            machine,
            handle,
            identity,
            session_id,
            runtime_id,
            _root: root,
        }
    }

    /// The member's own operation as its runtime's registry holds it: the
    /// one operation of a mob member that has not ended.
    async fn member_operation(&self) -> OperationLifecycleSnapshot {
        let registry = self
            .machine
            .ops_lifecycle_registry(&self.session_id)
            .await
            .expect("the member's runtime has an operations registry");
        let mut own: Vec<OperationLifecycleSnapshot> = registry
            .list_operations()
            .expect("the registry lists its operations")
            .into_iter()
            .filter(|operation| {
                operation.kind == OperationKind::MobMemberChild && !operation.terminal
            })
            .collect();
        assert_eq!(
            own.len(),
            1,
            "the member's runtime holds one member operation that has not ended: {own:?}"
        );
        own.remove(0)
    }

    /// The stored operations row of the member's runtime, read through the
    /// store itself, as JSON: a row compares it whole. The read is a call
    /// through the store that needs the scope, so it recovers a scope the
    /// store can recover.
    async fn stored_operations(&self) -> serde_json::Value {
        let stored = self
            .store
            .load_ops_lifecycle(&self.runtime_id)
            .await
            .expect("the store itself reads the operations row")
            .expect("the runtime has an operations row");
        serde_json::to_value(&stored).expect("the operations row serializes")
    }

    /// How many of the session's stored inputs are consumed.
    async fn consumed_inputs(&self) -> usize {
        self.store
            .load_input_states(&self.runtime_id)
            .await
            .expect("the store reads the runtime's inputs")
            .iter()
            .filter(|row| {
                matches!(
                    row,
                    InputStateRow::Decoded(stored)
                        if stored.seed.phase == InputLifecycleState::Consumed
                )
            })
            .count()
    }

    /// One turn of the member, and what it answered.
    async fn a_turn(&self, text: &str) -> Result<(), String> {
        self.a_turn_of(&self.identity, text).await
    }

    /// One turn of the member `identity`, and what it answered.
    async fn a_turn_of(&self, identity: &AgentIdentity, text: &str) -> Result<(), String> {
        let spec =
            BoundedResultSpec::new("reload-after-recovery", 4096).expect("bounded result spec");
        match self
            .handle
            .start_work_for_identity_bounded(
                identity.clone(),
                WorkSpec::new(text, WorkOrigin::Internal),
                HandlingMode::Queue,
                spec.clone(),
            )
            .await
        {
            Ok(turn) => match tokio::time::timeout(WAIT, turn.wait_bounded(spec)).await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(format!("failed: {error}")),
                Err(_) => Err("did not answer".to_string()),
            },
            Err(error) => Err(format!("not admitted: {error}")),
        }
    }

    /// Spawn a second member, live as the first. Its identity sorts after
    /// the first member's: the roster lists members by identity, and a
    /// destroy reloads them in that order.
    async fn spawn_a_second_member(&self) -> SecondMember {
        let identity = AgentIdentity::from(format!("second-{}", Uuid::new_v4().simple()));
        assert!(
            identity > self.identity,
            "the row's premise: the second member is listed after the first"
        );
        self.handle
            .spawn_spec(SpawnMemberSpec::new("lead", identity.clone()))
            .await
            .expect("spawn the second member");
        let session_id = self
            .handle
            .resolve_bridge_session_id(&identity)
            .await
            .expect("a session-backed member");
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        SecondMember {
            identity,
            session_id,
            runtime_id,
        }
    }

    /// The second member's scope is refused under the token the writer holds
    /// now, and a turn of the member is refused on it: its registration
    /// needs a reload that the store cannot make until the writer has lost
    /// and regained its fence once more.
    async fn the_second_members_scope_is_refused_under_the_writers_token(
        &self,
        second: &SecondMember,
    ) {
        self.control.refused_commits.store(1, Ordering::SeqCst);
        let written = self
            .store
            .compare_and_swap_runtime_delivery_authority(
                &second.runtime_id,
                None,
                meerkat_runtime::store::RuntimeDeliveryAuthorityRecord::from_parts(
                    1,
                    br#"{"state":1}"#.to_vec(),
                ),
                None,
            )
            .await;
        assert!(
            written.is_err(),
            "the write whose batch the host refused was answered as written"
        );
        assert_eq!(
            self.control.refused_commits.swap(0, Ordering::SeqCst),
            0,
            "the host's refusal was not spent on the write's batch"
        );
        assert!(
            self.store.refuses_runtime_until_reopen(&second.runtime_id),
            "the realm does not refuse the second member's runtime scope"
        );
        let refused = self
            .a_turn_of(
                &second.identity,
                "a turn of the second member while its scope is refused",
            )
            .await;
        assert!(
            refused.is_err(),
            "the row's premise: a turn on a refused scope is not served"
        );
        assert!(
            self.machine
                .durability_reload_required(&second.session_id)
                .await
                .is_some(),
            "the row's premise: the refused turn leaves the second member in need of a reload"
        );
    }

    /// The host refuses the batch of one write to the member's runtime
    /// scope, after the store's memory changed: the realm poisons the scope
    /// and its writer keeps the fence.
    async fn the_host_refuses_one_batch_of_the_members_scope(&self) {
        self.control.refused_commits.store(1, Ordering::SeqCst);
        let written = self
            .store
            .compare_and_swap_runtime_delivery_authority(
                &self.runtime_id,
                None,
                meerkat_runtime::store::RuntimeDeliveryAuthorityRecord::from_parts(
                    1,
                    br#"{"state":1}"#.to_vec(),
                ),
                None,
            )
            .await;
        assert!(
            written.is_err(),
            "the write whose batch the host refused was answered as written"
        );
        assert_eq!(
            self.control.refused_commits.swap(0, Ordering::SeqCst),
            0,
            "the host's refusal was not spent on the write's batch"
        );
        assert!(
            self.store.refuses_runtime_until_reopen(&self.runtime_id),
            "the realm does not refuse the member's runtime scope"
        );
    }

    /// The writer loses its fence and acquires it again under a higher
    /// token: from then on the store recovers the scope at the next call
    /// through the store that needs it.
    async fn the_writer_loses_and_regains_its_fence(&self) {
        let held = self.realm.fence();
        self.control.acquires_fail.store(true, Ordering::SeqCst);
        self.control.hang_next_renew.store(true, Ordering::SeqCst);
        tokio::time::timeout(WAIT, async {
            while self.realm.lease_is_live() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the writer stops once its renew does not answer");
        // The lease the writer held at the store ends before it asks again.
        self.host.inner.lapse_fence_leases();
        self.control.acquires_fail.store(false, Ordering::SeqCst);
        tokio::time::timeout(WAIT, async {
            while !(self.realm.lease_is_live() && self.realm.fence() > held) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the writer acquires its fence again under a higher token");
    }

    /// The outage every row starts from: the member's scope is refused, a
    /// turn is refused on it and leaves the member's registration in need
    /// of a reload, and the writer is back under a higher token. Nothing has
    /// read the scope through the store since.
    async fn an_outage_leaves_the_member_in_need_of_a_reload(&self) {
        self.the_host_refuses_one_batch_of_the_members_scope().await;
        let refused = self.a_turn("a turn while the scope is refused").await;
        assert!(
            refused.is_err(),
            "the row's premise: a turn on a refused scope is not served"
        );
        assert!(
            self.machine
                .durability_reload_required(&self.session_id)
                .await
                .is_some(),
            "the row's premise: the refused turn leaves the registration in need of a reload"
        );
        self.the_writer_loses_and_regains_its_fence().await;
    }

    /// The host releases the member and wakes it again: the member is then
    /// live by a restore of its durable session, on the session it had.
    async fn release_and_wake(&self) {
        tokio::time::timeout(WAIT, self.handle.release_member(&self.identity))
            .await
            .expect("the release answers")
            .expect("the member is released");
        tokio::time::timeout(WAIT, self.handle.ensure_member_live(&self.identity))
            .await
            .expect("the wake answers")
            .expect("the member is woken");
        let session_id = self
            .handle
            .resolve_bridge_session_id(&self.identity)
            .await
            .expect("a session-backed member");
        assert_eq!(
            session_id, self.session_id,
            "the row's premise: the member wakes on the session it had"
        );
    }

    /// The host's reload of the member, asked once.
    async fn reload_once(&self) -> Result<crate::MemberReloadOutcome, String> {
        self.reload_once_typed()
            .await
            .map_err(|error| error.to_string())
    }

    /// The host's reload of the member, asked once, with the mob's own
    /// error.
    async fn reload_once_typed(&self) -> Result<crate::MemberReloadOutcome, MobError> {
        tokio::time::timeout(WAIT, self.handle.reload_member_registration(&self.identity))
            .await
            .expect("the reload answers")
    }

    /// The host's reload of the member, asked again while it answers the
    /// refused reload a later call clears: `MemberReloadRefused` for the
    /// member's session, whose data says that asking again can succeed.
    /// At most `RELOAD_ASKINGS` askings, `RELOAD_ASKING_PAUSE` apart.
    /// Answers the first answer of another kind, or the last refusal once
    /// the bound is spent, and how many askings it took.
    async fn reload_asked_again_while_refused_for_now(
        &self,
    ) -> (Result<crate::MemberReloadOutcome, MobError>, u32) {
        let mut askings = 0;
        loop {
            askings += 1;
            let answer = self.reload_once_typed().await;
            let refused_for_now = matches!(
                &answer,
                Err(refusal @ MobError::MemberReloadRefused { session_id, .. })
                    if session_id == &self.session_id && refusal.says_retryable()
            );
            if !refused_for_now || askings == RELOAD_ASKINGS {
                return (answer, askings);
            }
            tokio::time::sleep(RELOAD_ASKING_PAUSE).await;
        }
    }

    /// The store comes to hold the member's operation ended, while the
    /// member's registration still holds it running: another registry's
    /// row, written through the store itself, as a batch that landed after
    /// its answer was lost leaves it. The read before the write recovers the
    /// scope. Answers the stored row.
    async fn the_store_holds_the_members_operation_ended(
        &self,
        operation: &OperationLifecycleSnapshot,
    ) -> serde_json::Value {
        let epoch = self
            .store
            .load_ops_lifecycle(&self.runtime_id)
            .await
            .expect("the store itself reads the operations row")
            .expect("the runtime has an operations row")
            .epoch_id;
        let other = meerkat_runtime::RuntimeOpsLifecycleRegistry::new();
        other
            .register_operation(OperationSpec {
                id: operation.id.clone(),
                kind: operation.kind,
                owner_session_id: operation.owner_session_id.clone(),
                display_name: operation.display_name.clone(),
                source_label: operation.source_label.clone(),
                operation_source: operation.operation_source.clone(),
                child_session_id: operation.child_session_id.clone(),
                expect_peer_channel: operation.expect_peer_channel,
            })
            .expect("another registry registers the member's operation");
        other
            .provisioning_succeeded(&operation.id)
            .expect("another registry's operation runs");
        other
            .complete_operation(
                &operation.id,
                OperationResult {
                    id: operation.id.clone(),
                    content: "ended in the store".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect("another registry ends the member's operation");
        let ended_row = other
            .capture_persistence_snapshot(epoch, &meerkat_core::EpochCursorState::new())
            .expect("another registry's row");
        self.store
            .persist_ops_lifecycle(&self.runtime_id, &ended_row)
            .await
            .expect("the store itself writes the operations row");
        self.stored_operations().await
    }

    /// The store comes to hold an operations row of another registration for
    /// the member's runtime: a row of a registry of its own, under an epoch
    /// the member's registration never had, written through the store
    /// itself. The read before the write recovers the scope. Answers the
    /// row's epoch.
    async fn the_store_holds_an_operations_row_of_another_epoch(
        &self,
    ) -> meerkat_core::RuntimeEpochId {
        self.stored_operations().await;
        let other = meerkat_runtime::RuntimeOpsLifecycleRegistry::new();
        let epoch = meerkat_core::RuntimeEpochId::new();
        let row = other
            .capture_persistence_snapshot(epoch.clone(), &meerkat_core::EpochCursorState::new())
            .expect("another registry's row");
        self.store
            .persist_ops_lifecycle(&self.runtime_id, &row)
            .await
            .expect("the store itself writes the operations row");
        epoch
    }

    /// As [`Self::the_store_holds_an_operations_row_of_another_epoch`], and
    /// the other registration's row holds a running operation of the member
    /// under an id of its own, beside which the member's own operation is
    /// absent. Answers the row's epoch.
    async fn the_store_holds_another_registrations_row_with_an_operation_of_the_member(
        &self,
        operation: &OperationLifecycleSnapshot,
    ) -> meerkat_core::RuntimeEpochId {
        self.stored_operations().await;
        let other = meerkat_runtime::RuntimeOpsLifecycleRegistry::new();
        let id = OperationId::new();
        other
            .register_operation(OperationSpec {
                id: id.clone(),
                kind: operation.kind,
                owner_session_id: operation.owner_session_id.clone(),
                display_name: operation.display_name.clone(),
                source_label: operation.source_label.clone(),
                operation_source: operation.operation_source.clone(),
                child_session_id: operation.child_session_id.clone(),
                expect_peer_channel: operation.expect_peer_channel,
            })
            .expect("another registry registers an operation of the member");
        other
            .provisioning_succeeded(&id)
            .expect("another registry's operation runs");
        let epoch = meerkat_core::RuntimeEpochId::new();
        let row = other
            .capture_persistence_snapshot(epoch.clone(), &meerkat_core::EpochCursorState::new())
            .expect("another registry's row");
        self.store
            .persist_ops_lifecycle(&self.runtime_id, &row)
            .await
            .expect("the store itself writes the operations row");
        epoch
    }

    /// The store comes to hold the member's operation id under another
    /// source: another registry's row under the stored row's own epoch, in
    /// which an operation of that id runs for another session's child. The
    /// read before the write recovers the scope.
    async fn the_store_holds_the_members_operation_id_under_another_source(
        &self,
        operation: &OperationLifecycleSnapshot,
    ) {
        let epoch = self
            .store
            .load_ops_lifecycle(&self.runtime_id)
            .await
            .expect("the store itself reads the operations row")
            .expect("the runtime has an operations row")
            .epoch_id;
        let other = meerkat_runtime::RuntimeOpsLifecycleRegistry::new();
        other
            .register_operation(OperationSpec {
                id: operation.id.clone(),
                kind: operation.kind,
                owner_session_id: operation.owner_session_id.clone(),
                display_name: operation.display_name.clone(),
                source_label: operation.source_label.clone(),
                operation_source: Some(OperationSource::session_child(SessionId::new())),
                child_session_id: operation.child_session_id.clone(),
                expect_peer_channel: operation.expect_peer_channel,
            })
            .expect("another registry registers the id under another source");
        other
            .provisioning_succeeded(&operation.id)
            .expect("another registry's operation runs");
        let row = other
            .capture_persistence_snapshot(epoch, &meerkat_core::EpochCursorState::new())
            .expect("another registry's row");
        self.store
            .persist_ops_lifecycle(&self.runtime_id, &row)
            .await
            .expect("the store itself writes the operations row");
    }

    /// What the store holds for the member's runtime now, read through the
    /// store itself.
    async fn stored_end(&self) -> StoredEnd {
        let operations_row_stands = self
            .store
            .load_ops_lifecycle(&self.runtime_id)
            .await
            .expect("the store itself reads the operations row")
            .is_some();
        let lifecycle = meerkat_runtime::store::load_runtime_state(
            self.store.as_ref() as &dyn meerkat_runtime::RuntimeStore,
            &self.runtime_id,
        )
        .await
        .expect("the store itself reads the lifecycle record")
        .map(|state| format!("{state:?}"));
        (operations_row_stands, lifecycle)
    }

    /// Whether the store refuses an operations row under `epoch` for the
    /// member's runtime as a write for a retired epoch.
    async fn the_store_refuses_a_row_of_the_retired_epoch(
        &self,
        epoch: &meerkat_core::RuntimeEpochId,
    ) -> bool {
        let other = meerkat_runtime::RuntimeOpsLifecycleRegistry::new();
        let row = other
            .capture_persistence_snapshot(epoch.clone(), &meerkat_core::EpochCursorState::new())
            .expect("a row of the retired epoch");
        matches!(
            self.store
                .persist_ops_lifecycle(&self.runtime_id, &row)
                .await,
            Err(meerkat_runtime::store::RuntimeStoreError::OpsLifecycleEpochRetired { .. })
        )
    }

    /// The stored end of a teardown that took another registration's row
    /// (`adopted` is its epoch) as a restart would: what the same verb leaves
    /// for a member that needed no reload (`plain`). Where that verb's end
    /// removes the operations row, the adopted row is gone and its epoch is
    /// retired.
    async fn assert_the_stored_end_of(
        &self,
        verb: Teardown,
        adopted: &meerkat_core::RuntimeEpochId,
        plain: &StoredEnd,
    ) {
        let end = self.stored_end().await;
        println!(
            "the stored end of the {verb:?}: operations row stands: {}; lifecycle: {:?}; for a              member that needed no reload: operations row stands: {}; lifecycle: {:?}",
            end.0, end.1, plain.0, plain.1
        );
        assert_eq!(
            &end, plain,
            "the {verb:?} left another stored end than for a member that needed no reload"
        );
        if !plain.0 {
            assert!(
                self.the_store_refuses_a_row_of_the_retired_epoch(adopted)
                    .await,
                "the {verb:?} did not retire the epoch of the row it adopted"
            );
        }
    }

    /// Another writer commits in the realm while this one is stopped. The
    /// writer loses its fence; a second realm over the same host store
    /// acquires it, writes one batch for a runtime of its own and goes; this
    /// writer is then let acquire again. Its re-acquire lists a batch it did
    /// not write, and the realm is lost: it refuses every call from then on.
    async fn another_writer_commits_while_the_writer_is_stopped(&self) {
        self.control.acquires_fail.store(true, Ordering::SeqCst);
        self.control.hang_next_renew.store(true, Ordering::SeqCst);
        tokio::time::timeout(WAIT, async {
            while self.realm.lease_is_live() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the writer stops once its renew does not answer");
        self.host.inner.lapse_fence_leases();
        {
            let other_realm = SpiRealm::open(
                Arc::new(AnotherWriter(Arc::clone(&self.host))) as Arc<dyn HostStore>,
                SpiRealmConfig {
                    renew_timeout: Duration::from_secs(1),
                    ..SpiRealmConfig::default()
                },
            )
            .await
            .expect("another writer's realm opens");
            let other_store = SpiRuntimeStore::open(Arc::clone(&other_realm))
                .await
                .expect("another writer's runtime store opens");
            let landed = other_store
                .compare_and_swap_runtime_delivery_authority(
                    &meerkat_runtime::LogicalRuntimeId::for_session(&SessionId::new()),
                    None,
                    meerkat_runtime::store::RuntimeDeliveryAuthorityRecord::from_parts(
                        1,
                        br#"{"state":1}"#.to_vec(),
                    ),
                    None,
                )
                .await;
            assert!(
                landed.is_ok(),
                "the row's premise: another writer's batch lands: {:?}",
                landed.as_ref().err().map(ToString::to_string)
            );
            drop(other_store);
            drop(other_realm);
        }
        self.host.inner.lapse_fence_leases();
        self.control.acquires_fail.store(false, Ordering::SeqCst);
        tokio::time::timeout(WAIT, async {
            while self.realm.realm_poisoned().is_none() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the writer's re-acquire finds another writer's batch and loses the realm");
    }

    /// The outage of the rows on a realm another writer committed in: the
    /// member's scope is refused, a turn is refused on it and leaves the
    /// member's registration in need of a reload, and the writer's return
    /// loses the realm.
    async fn an_outage_ends_with_the_realm_lost_to_another_writer(&self) {
        self.the_host_refuses_one_batch_of_the_members_scope().await;
        let refused = self.a_turn("a turn while the scope is refused").await;
        assert!(
            refused.is_err(),
            "the row's premise: a turn on a refused scope is not served"
        );
        assert!(
            self.machine
                .durability_reload_required(&self.session_id)
                .await
                .is_some(),
            "the row's premise: the refused turn leaves the registration in need of a reload"
        );
        self.another_writer_commits_while_the_writer_is_stopped()
            .await;
    }

    /// Every scope's head, of every kind, as the host store itself lists
    /// them, past the realm, which refuses. A batch that lands for a scope
    /// moves its head (version, commit and head bytes), and no row of a
    /// scope changes without a batch.
    async fn host_heads(&self) -> Vec<ScopeHead> {
        let mut heads = Vec::new();
        for kind in [
            ScopeKind::Session,
            ScopeKind::Identity,
            ScopeKind::Mob,
            ScopeKind::Record,
        ] {
            let page = self
                .host
                .inner
                .list_heads(kind, None, 1024)
                .await
                .expect("the host store lists its heads");
            assert!(
                page.next.is_none() && page.conflicts.is_empty(),
                "the row's premise: one page of heads, none conflicted"
            );
            heads.extend(page.heads);
        }
        heads
    }

    /// Ask `verb` of the mob for the member and answer its refusal's text,
    /// or `None` when the verb went through.
    async fn teardown_refusal(&self, verb: Teardown) -> Option<String> {
        match verb {
            Teardown::Retirement => {
                tokio::time::timeout(WAIT, self.handle.retire(self.identity.clone()))
                    .await
                    .expect("the retirement answers")
                    .err()
                    .map(|refusal| refusal.to_string())
            }
            Teardown::Destroy => tokio::time::timeout(WAIT, self.handle.destroy())
                .await
                .expect("the destroy answers")
                .err()
                .map(|refusal| refusal.to_string()),
            Teardown::Shutdown => tokio::time::timeout(WAIT, self.handle.shutdown())
                .await
                .expect("the shutdown answers")
                .err()
                .map(|refusal| refusal.to_string()),
        }
    }

    /// The member's registration is replaced over another registration's row
    /// by a reload that tells the mob nothing: the discard before an exact
    /// unregister, asked with no operations adapter, asks for no operation to
    /// be kept and touches no binding of the mob.
    async fn a_reload_replaces_the_registration_and_tells_the_mob_nothing(&self) {
        use crate::runtime::provisioner::{DegradedUnregisterStep, MemberSessionDisposalArc};
        self.an_outage_leaves_the_member_in_need_of_a_reload().await;
        self.the_store_holds_an_operations_row_of_another_epoch()
            .await;
        let registration = self
            .machine
            .current_session_registration_witness(&self.session_id)
            .await
            .expect("the member's runtime is registered");
        let step = MemberSessionDisposalArc::discard_degraded_registration_first(
            &self.machine,
            None,
            &registration,
            None,
            Instant::now() + WAIT,
        )
        .await;
        assert!(
            matches!(step, DegradedUnregisterStep::Replaced { .. }),
            "the row's premise: a discard that keeps no operation replaces the registration"
        );
    }

    /// Let the row's mob go once a teardown verb is over: a retirement
    /// leaves the mob running, a destroy and a shutdown do not.
    async fn leave_after(self, verb: Teardown) {
        match verb {
            Teardown::Retirement => self.close().await,
            Teardown::Destroy | Teardown::Shutdown => {
                let mob_id = self.handle.mob_id().clone();
                drop(self.handle);
                await_supervisor_route_release(&mob_id).await;
            }
        }
    }

    /// What a refusal to keep the member's operation leaves: the stored row
    /// as it was, and the member's registration still waiting for a reload
    /// with the operation running.
    async fn assert_the_refusal_changed_nothing(
        &self,
        before: &serde_json::Value,
        operation: &OperationLifecycleSnapshot,
    ) {
        assert_eq!(
            &self.stored_operations().await,
            before,
            "the refusal changed the stored row"
        );
        assert!(
            self.machine
                .durability_reload_required(&self.session_id)
                .await
                .is_some(),
            "the refusal left the member without its wait for a reload"
        );
        let held = self.member_operation().await;
        assert_eq!(
            (&held.id, held.status),
            (&operation.id, OperationStatus::Running),
            "the refusal changed the member's operation"
        );
    }

    /// Shut the mob down and let its supervisor route go.
    async fn close(self) {
        let mob_id = self.handle.mob_id().clone();
        let _ = tokio::time::timeout(WAIT, self.handle.shutdown()).await;
        drop(self.handle);
        await_supervisor_route_release(&mob_id).await;
    }
}

// A refused write has a known outcome. Here the host can also accept
// the write and lose its reply, so the member must wait for the newer
// fence even after the host can answer all its probes again.
async fn reload_after_lost_reply(apply: bool) {
    use meerkat_runtime::store::{
        RuntimeDeliveryAuthorityCasOutcome as Cas, RuntimeDeliveryAuthorityRecord as Record,
        RuntimeStoreError,
    };
    let rig = Rig::with_commit_budget(Duration::from_millis(500)).await;
    let operation = rig.member_operation().await;
    let before = rig
        .machine
        .current_session_registration_witness(&rig.session_id)
        .await
        .expect("live registration");
    let original = Record::from_parts(1, br#"{"state":1}"#.to_vec());
    let write = || {
        rig.store.compare_and_swap_runtime_delivery_authority(
            &rig.runtime_id,
            None,
            original.clone(),
            None,
        )
    };
    *rig.control.reply_loss.lock().expect("reply state") = ReplyLoss::Armed { apply };
    let result = write().await;
    assert!(
        matches!(
            result,
            Err(RuntimeStoreError::UnsettledPastRetryBudget { .. })
        ),
        "the member's batch must be unsettled, got {result:?}"
    );
    {
        let mut fault = rig.control.reply_loss.lock().expect("reply state");
        let ReplyLoss::Hidden(id) = &*fault else {
            panic!("the host did not see the batch");
        };
        *fault = ReplyLoss::Recovered(id.clone());
    }
    assert!(rig.realm.lease_is_live());
    assert!(rig.store.refuses_runtime_until_reopen(&rig.runtime_id));
    assert!(rig.a_turn("before reconciliation").await.is_err());
    assert!(
        rig.machine
            .durability_reload_required(&rig.session_id)
            .await
            .is_some()
    );
    assert!(
        rig.store
            .load_runtime_delivery_authority(&rig.runtime_id)
            .await
            .is_err()
    );
    rig.the_writer_loses_and_regains_its_fence().await;

    // Open a second adapter on this same realm for the first read.
    // The original adapter and its member have to see the same recovery.
    let reader = SpiRuntimeStore::open(Arc::clone(&rig.realm))
        .await
        .expect("second adapter");
    let observed = reader
        .load_runtime_delivery_authority(&rig.runtime_id)
        .await
        .expect("reconcile");
    assert_eq!(observed, apply.then_some(original.clone()));
    let reloaded = rig.reload_once().await.expect("member reload");
    assert_eq!(
        reloaded.disposition,
        crate::MemberReloadDisposition::Discarded
    );
    let kept = rig.member_operation().await;
    assert_eq!(
        (&kept.id, kept.status),
        (&operation.id, OperationStatus::Running)
    );
    assert!(
        !rig.machine
            .unregister_session_registration_until_terminal_if_current(&before)
            .await
            .expect("the stale registration is gone")
    );
    let expected = if apply {
        Cas::Conflict(Some(original.clone()))
    } else {
        Cas::Applied(original.clone())
    };
    assert_eq!(write().await.expect("retry the original CAS"), expected);
    assert_eq!(
        reader
            .load_runtime_delivery_authority(&rig.runtime_id)
            .await
            .expect("shared view"),
        Some(original)
    );
    let consumed = rig.consumed_inputs().await;
    rig.a_turn("after reconciliation")
        .await
        .expect("member serves another turn");
    assert!(rig.consumed_inputs().await > consumed);
    rig.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_member_recovers_a_lost_reply_after_the_host_applied_the_batch() {
    reload_after_lost_reply(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_member_recovers_a_lost_reply_when_the_host_applied_nothing() {
    reload_after_lost_reply(false).await;
}

// The host reloads the member once the store has recovered its scope: at
// the first asking, with the member's operation kept, and nothing of the
// replaced registration written. The member then takes a turn, whose commit
// is in the store, and can be retired.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_member_is_reloaded_at_the_first_asking_once_its_scope_is_recovered() {
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;

    // A read through the store recovers the scope.
    let before = rig.stored_operations().await;
    assert!(
        !rig.store.refuses_runtime_until_reopen(&rig.runtime_id),
        "the row's premise: a read through the store recovered the scope"
    );

    let reloaded = rig.reload_once().await;
    assert_eq!(
        reloaded.as_ref().map(|outcome| outcome.disposition),
        Ok(crate::MemberReloadDisposition::Discarded),
        "the member is reloaded at the first asking"
    );
    assert!(
        rig.machine
            .durability_reload_required(&rig.session_id)
            .await
            .is_none(),
        "the reloaded member still needs a reload"
    );
    assert_eq!(
        rig.stored_operations().await,
        before,
        "the reload wrote something of the registration it replaced"
    );
    let kept = rig.member_operation().await;
    assert_eq!(
        (&kept.id, kept.status),
        (&operation.id, OperationStatus::Running),
        "the member's operation after the reload is not the operation it had, running"
    );

    let consumed = rig.consumed_inputs().await;
    rig.a_turn("a turn after the reload")
        .await
        .expect("the member takes a turn after the reload");
    assert!(
        rig.consumed_inputs().await > consumed,
        "the turn's commit is not in the store"
    );

    tokio::time::timeout(WAIT, rig.handle.retire(rig.identity.clone()))
        .await
        .expect("the retirement answers")
        .expect("the reloaded member is retired");
    rig.close().await;
}

// A member that did nothing during the outage. Its first turn afterwards
// goes through the handle its registration was built on, which recovers
// nothing: the turn is refused and the scope stays refused. The reload then
// recovers the scope itself and keeps the member's operation.
//
// This row asks the reload right after the refused turn, and so, unlike the
// rows around it, may have to ask more than once. The member's runtime loop
// reads its refused batch's stored row in that moment, through the handle
// the store refuses. A read of the session that finds the scope taken
// answers the scope's refusal at once, and the reload's first act is such a
// read: the reload then answers the refused reload a later call clears.
// The row asks again on exactly that answer and on no other, the reload is
// given within the stated bound of askings, and the row prints which asking
// it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_idle_through_the_outage_is_reloaded_after_its_first_refused_turn() {
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    rig.the_host_refuses_one_batch_of_the_members_scope().await;
    rig.the_writer_loses_and_regains_its_fence().await;

    let refused = rig.a_turn("the first turn after the outage").await;
    assert!(
        refused.is_err(),
        "the row's premise: the first turn goes through the old handle and is refused"
    );

    let (reloaded, askings) = rig.reload_asked_again_while_refused_for_now().await;
    println!(
        "the reload after the refused turn was answered at asking {askings} of at most \
         {RELOAD_ASKINGS}"
    );
    assert_eq!(
        reloaded
            .as_ref()
            .map(|outcome| outcome.disposition)
            .map_err(ToString::to_string),
        Ok(crate::MemberReloadDisposition::Discarded),
        "the member is not reloaded after {askings} askings"
    );
    let kept = rig.member_operation().await;
    assert_eq!(
        (&kept.id, kept.status),
        (&operation.id, OperationStatus::Running),
        "the member's operation after the reload is not the operation it had, running"
    );
    rig.a_turn("a turn after the reload")
        .await
        .expect("the member takes a turn after the reload");
    rig.close().await;
}

// A member that was released and woken before the outage: it is live by a
// restore of its durable session, on a registration built from the store,
// and the store holds what the registration before it ended. The reload
// keeps the operation the member has now.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_live_by_a_restore_is_reloaded_once_its_scope_is_recovered() {
    let rig = Rig::open().await;
    rig.release_and_wake().await;
    let operation = rig.member_operation().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;

    let reloaded = rig.reload_once().await;
    assert_eq!(
        reloaded.as_ref().map(|outcome| outcome.disposition),
        Ok(crate::MemberReloadDisposition::Discarded),
        "the member is reloaded at the first asking"
    );
    let kept = rig.member_operation().await;
    assert_eq!(
        (&kept.id, kept.status),
        (&operation.id, OperationStatus::Running),
        "the member's operation after the reload is not the operation it had, running"
    );
    rig.a_turn("a turn after the reload")
        .await
        .expect("the member takes a turn after the reload");
    rig.close().await;
}

// The host's other way with a reloaded member: a release, and a wake on the
// member's session. The member then takes a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reloaded_member_is_released_and_woken_and_takes_a_turn() {
    let rig = Rig::open().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;

    let reloaded = rig.reload_once().await;
    assert_eq!(
        reloaded.as_ref().map(|outcome| outcome.disposition),
        Ok(crate::MemberReloadDisposition::Discarded),
        "the member is reloaded at the first asking"
    );
    rig.release_and_wake().await;
    rig.a_turn("a turn after the release and the wake")
        .await
        .expect("the member takes a turn after the release and the wake");
    rig.close().await;
}

// A retirement asked while the member still needs its reload: the
// retirement reloads the registration itself, with the member's operation,
// and ends with the member retired.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_in_need_of_a_reload_is_retired_once_its_scope_can_be_recovered() {
    let rig = Rig::open().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;

    let retired = tokio::time::timeout(WAIT, rig.handle.retire(rig.identity.clone()))
        .await
        .expect("the retirement answers");
    assert!(
        retired.is_ok(),
        "a member in need of a reload is not retired: {:?}",
        retired.as_ref().map_err(ToString::to_string)
    );
    let left = rig
        .handle
        .get_member(&rig.identity)
        .await
        .expect("the roster answers");
    assert!(
        left.is_none(),
        "the retired member is still in the roster: {left:?}"
    );
    rig.close().await;
}

// A destroy asked while the member still needs its reload, and before any
// call through the store has recovered the scope: the destroy's reload
// reads nothing first, so the scope is still poisoned when it runs. It
// recovers the scope itself, and the destroy completes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_whose_member_needs_a_reload_is_destroyed_once_its_scope_can_be_recovered() {
    let rig = Rig::open().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    assert!(
        rig.store.refuses_runtime_until_reopen(&rig.runtime_id),
        "the row's premise: no call has recovered the scope yet"
    );

    let destroyed = tokio::time::timeout(WAIT, rig.handle.destroy())
        .await
        .expect("the destroy answers");
    assert!(
        destroyed.is_ok(),
        "a mob whose member needs a reload is not destroyed: {:?}",
        destroyed.as_ref().map(|_| ()).map_err(ToString::to_string)
    );
    let mob_id = rig.handle.mob_id().clone();
    drop(rig.handle);
    await_supervisor_route_release(&mob_id).await;
}

// A shutdown asked while the member still needs its reload: the teardown
// replaces the registration first, with the member's operation, and
// unregisters the replacement.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_whose_member_needs_a_reload_is_shut_down_once_its_scope_can_be_recovered() {
    let rig = Rig::open().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;

    let shut_down = tokio::time::timeout(WAIT, rig.handle.shutdown())
        .await
        .expect("the shutdown answers");
    assert!(
        shut_down.is_ok(),
        "a mob whose member needs a reload is not shut down: {:?}",
        shut_down.as_ref().map_err(ToString::to_string)
    );
    assert!(
        rig.machine
            .current_session_registration_witness(&rig.session_id)
            .await
            .is_none(),
        "the shutdown left the member's runtime registered"
    );
    let mob_id = rig.handle.mob_id().clone();
    drop(rig.handle);
    await_supervisor_route_release(&mob_id).await;
}

/// Whether `text` carries the runtime's refusal to keep `operation` because
/// it has ended, and does not read as a recovery that is repair-blocked.
fn refuses_the_ended_operation(text: &str, operation: &OperationId) -> bool {
    text.contains(&format!("cannot keep operation {operation}"))
        && text.contains("the operation has ended")
        && !text.contains("repair-blocked")
}

// The store holds the member's operation ended, while the member's
// registration still holds it running. A reload cannot keep it: the runtime
// refuses, naming the operation, and asking again answers the same.
//
// The reload verb answers that refusal typed: the session, the operation
// and that it has ended, apart from its internal failures and from the
// refusals a host is told to ask again later, with data that says a repeat
// does not help. It changes nothing. The row ends on the refusal and leaves
// its mob as it is; the three rows after it tear such a mob down.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_cannot_keep_a_member_operation_the_store_holds_ended() {
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    let before = rig
        .the_store_holds_the_members_operation_ended(&operation)
        .await;

    let refusal = match rig.reload_once_typed().await {
        Ok(outcome) => panic!(
            "a reload kept an operation the store holds ended: {:?}",
            outcome.disposition
        ),
        Err(refusal) => refusal,
    };
    assert!(
        matches!(
            &refusal,
            MobError::MemberReloadOperationNotKept {
                session_id,
                operation_id,
                refusal: meerkat_runtime::ReloadOperationRefusal::Ended,
            } if session_id == &rig.session_id && operation_id == &operation.id
        ),
        "the reload verb did not answer typed that it cannot keep the ended operation: \
         {refusal:?}"
    );
    assert!(
        !refusal.says_retryable(),
        "the refusal reads as one a later call can clear: {:?}",
        refusal.structured_data()
    );
    assert_eq!(
        refusal.failure_class(),
        crate::MobFailureClass::Internal,
        "the refusal left the class of the internal failure it used to be"
    );
    assert!(
        refuses_the_ended_operation(&refusal.to_string(), &operation.id),
        "the refusal's text does not name the operation the store holds ended: {refusal}"
    );
    rig.assert_the_refusal_changed_nothing(&before, &operation)
        .await;
}

// The teardown verbs take the refusal as the word on the member's operation:
// it has ended, so they have nothing of it to keep. Each asks the reload
// again without the operation and goes on, so that such a member is not left
// with no verb that gets it away. The three rows below are the retirement,
// the destroy and the shutdown.
//
// The retirement reloads the member at its boundary, without the operation
// at the second asking, and retires it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_whose_operation_the_store_holds_ended_is_retired() {
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    rig.the_store_holds_the_members_operation_ended(&operation)
        .await;

    let retired = tokio::time::timeout(WAIT, rig.handle.retire(rig.identity.clone()))
        .await
        .expect("the retirement answers");
    assert!(
        retired.is_ok(),
        "a member whose operation the store holds ended is not retired: {:?}",
        retired.as_ref().map_err(ToString::to_string)
    );
    let left = rig
        .handle
        .get_member(&rig.identity)
        .await
        .expect("the roster answers");
    assert!(
        left.is_none(),
        "the retired member is still in the roster: {left:?}"
    );
    rig.close().await;
}

// The destroy reloads the member first, without the operation at the second
// asking, and completes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_whose_member_operation_the_store_holds_ended_is_destroyed() {
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    rig.the_store_holds_the_members_operation_ended(&operation)
        .await;

    let destroyed = tokio::time::timeout(WAIT, rig.handle.destroy())
        .await
        .expect("the destroy answers");
    assert!(
        destroyed.is_ok(),
        "a mob whose member operation the store holds ended is not destroyed: {:?}",
        destroyed.as_ref().map(|_| ()).map_err(ToString::to_string)
    );
    let mob_id = rig.handle.mob_id().clone();
    drop(rig.handle);
    await_supervisor_route_release(&mob_id).await;
}

// The shutdown replaces the registration that waits for a reload, without
// the operation at the second asking, and unregisters the replacement.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_whose_member_operation_the_store_holds_ended_is_shut_down() {
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    rig.the_store_holds_the_members_operation_ended(&operation)
        .await;

    let shut_down = tokio::time::timeout(WAIT, rig.handle.shutdown())
        .await
        .expect("the shutdown answers");
    assert!(
        shut_down.is_ok(),
        "a mob whose member operation the store holds ended is not shut down: {:?}",
        shut_down.as_ref().map_err(ToString::to_string)
    );
    assert!(
        rig.machine
            .current_session_registration_witness(&rig.session_id)
            .await
            .is_none(),
        "the shutdown left the member's runtime registered"
    );
    let mob_id = rig.handle.mob_id().clone();
    drop(rig.handle);
    await_supervisor_route_release(&mob_id).await;
}

// The turn-finalization boundary of a disposal asks the reload itself when
// the registration still has its runtime owner there. In the three rows
// above an earlier step has already replaced the registration, so the
// boundary's own asking is not reached. This row reaches it with a member
// that needs no reload, and sets that reload's answer once: refused for an
// operation that has ended. The boundary asks again without the operation,
// and the destroy completes.
//
// What the row holds is that the boundary asks again. Its member needs no
// reload, so the second asking discards nothing here: the discard without
// the operation and the binding's move onto a successor that holds the
// operation ended are held by the retirement row above, through the earlier
// step, and by the runtime crate's row of a reload asked again. No single
// row runs the boundary's own discard on a real refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disposal_whose_boundary_reload_is_refused_for_an_ended_operation_goes_on() {
    use crate::runtime::provisioner::disposal_reload_test_hooks as disposal;
    let rig = Rig::open().await;
    disposal::answer_next_boundary_reload_as(
        &rig.session_id,
        rig.member_operation().await.id,
        meerkat_runtime::ReloadOperationRefusal::Ended,
    );

    let destroyed = tokio::time::timeout(WAIT, rig.handle.destroy())
        .await
        .expect("the destroy answers");
    assert!(
        destroyed.is_ok(),
        "a disposal whose boundary reload is refused for an ended operation did not go on: {:?}",
        destroyed.as_ref().map(|_| ()).map_err(ToString::to_string)
    );
    assert!(
        !disposal::boundary_reload_answer_is_armed(&rig.session_id),
        "the row's premise: the disposal asked its boundary for a reload"
    );
    let mob_id = rig.handle.mob_id().clone();
    drop(rig.handle);
    await_supervisor_route_release(&mob_id).await;
}

/// What the store holds for a member that needed no reload once `verb` is
/// over: the measure for a teardown that took another registration's row as
/// a restart would.
async fn the_stored_end_of_a_plain(verb: Teardown) -> StoredEnd {
    let rig = Rig::open().await;
    let refusal = rig.teardown_refusal(verb).await;
    assert_eq!(
        refusal, None,
        "the row's premise: the {verb:?} of a member that needs no reload goes through"
    );
    let end = rig.stored_end().await;
    rig.leave_after(verb).await;
    end
}

/// The body of a row whose member's stored operations row is another
/// registration's when `verb` is asked: the verb goes through, and the
/// stored end is the one the same verb leaves for a member that needed no
/// reload. With `with_an_operation_of_the_member` the other registration's
/// row holds a running operation of the member under an id of its own.
async fn a_teardown_takes_another_registrations_row_as_a_restart_would(
    verb: Teardown,
    with_an_operation_of_the_member: bool,
) {
    let plain = the_stored_end_of_a_plain(verb).await;
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    let adopted = if with_an_operation_of_the_member {
        rig.the_store_holds_another_registrations_row_with_an_operation_of_the_member(&operation)
            .await
    } else {
        rig.the_store_holds_an_operations_row_of_another_epoch()
            .await
    };

    let refusal = rig.teardown_refusal(verb).await;
    assert_eq!(
        refusal, None,
        "the {verb:?} did not go through over another registration's stored operations row"
    );
    assert!(
        rig.machine
            .current_session_registration_witness(&rig.session_id)
            .await
            .is_none(),
        "the {verb:?} left the member's runtime registered"
    );
    if matches!(verb, Teardown::Retirement) {
        let left = rig
            .handle
            .get_member(&rig.identity)
            .await
            .expect("the roster answers");
        assert!(
            left.is_none(),
            "the retired member is still in the roster: {left:?}"
        );
    }
    rig.assert_the_stored_end_of(verb, &adopted, &plain).await;
    rig.leave_after(verb).await;
}

// The stored operations row is another registration's: it carries an epoch
// the member's registration never had. The reload cannot keep the member's
// operation onto it. On a store that keeps writer generations this is
// answered only once this writer holds the realm's fence again, and a
// re-acquire that lists another writer's batch loses the realm instead: the
// row is this writer's own, as a restart of the process would find it. So a
// teardown takes it as a restart would: it asks the reload again without the
// operation, lets the member's binding go, and goes on to its normal end,
// which retires the epoch of the row it adopted. The three rows below are
// the retirement, the destroy and the shutdown; each ends as the same verb
// ends for a member that needed no reload.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_whose_stored_operations_row_is_another_registrations_is_retired() {
    a_teardown_takes_another_registrations_row_as_a_restart_would(Teardown::Retirement, false)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_whose_members_stored_operations_row_is_another_registrations_is_destroyed() {
    a_teardown_takes_another_registrations_row_as_a_restart_would(Teardown::Destroy, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_whose_members_stored_operations_row_is_another_registrations_is_shut_down() {
    a_teardown_takes_another_registrations_row_as_a_restart_would(Teardown::Shutdown, false).await;
}

// The same for the two verbs whose way passes the binding of the member's
// operation, over another registration's row that lacks the member's own
// operation and holds a running operation of the member under another id.
// The successor's registry then holds an operation the binding does not
// name, and not the one it names.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_is_retired_over_another_registrations_row_that_holds_an_operation_of_its_own() {
    a_teardown_takes_another_registrations_row_as_a_restart_would(Teardown::Retirement, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_is_destroyed_over_another_registrations_row_that_holds_an_operation_of_its_member() {
    a_teardown_takes_another_registrations_row_as_a_restart_would(Teardown::Destroy, true).await;
}

// The turn-finalization boundary's own asking, answered once as another
// epoch, as the row above it is answered once as an ended operation: the
// boundary asks again without the operation, and the destroy completes. As
// there, the member needs no reload, so the second asking discards nothing:
// what this row holds is that the boundary asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disposal_whose_boundary_reload_is_refused_for_another_epoch_goes_on() {
    use crate::runtime::provisioner::disposal_reload_test_hooks as disposal;
    let rig = Rig::open().await;
    disposal::answer_next_boundary_reload_as(
        &rig.session_id,
        rig.member_operation().await.id,
        meerkat_runtime::ReloadOperationRefusal::AnotherEpoch,
    );

    let destroyed = tokio::time::timeout(WAIT, rig.handle.destroy())
        .await
        .expect("the destroy answers");
    assert!(
        destroyed.is_ok(),
        "a disposal whose boundary reload is refused for another epoch did not go on: {:?}",
        destroyed.as_ref().map(|_| ()).map_err(ToString::to_string)
    );
    assert!(
        !disposal::boundary_reload_answer_is_armed(&rig.session_id),
        "the row's premise: the disposal asked its boundary for a reload"
    );
    let mob_id = rig.handle.mob_id().clone();
    drop(rig.handle);
    await_supervisor_route_release(&mob_id).await;
}

/// The body of the rows of a destroy that stops incomplete after it reloaded
/// a member over another registration's row, and is asked again. The mob has
/// two members. The first member's stored operations row is another
/// registration's. The second member's scope is refused under the token the
/// writer holds now, so its reload cannot be made yet. A destroy reloads its
/// members in the roster's order and stops at the first reload that fails:
/// it reloads the first member, stops at the second, and leaves the mob as
/// it was, with the first member seated. Once the writer has lost and
/// regained its fence the second member's scope can be recovered, and the
/// destroy asked again completes. With `wake_between` the first member is
/// released and woken between the two drives and takes a turn.
async fn a_destroy_stopped_at_its_second_member_completes_when_asked_again(wake_between: bool) {
    let rig = Rig::open().await;
    let second = rig.spawn_a_second_member().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    rig.the_store_holds_an_operations_row_of_another_epoch()
        .await;
    rig.the_second_members_scope_is_refused_under_the_writers_token(&second)
        .await;

    let first_drive = tokio::time::timeout(WAIT, rig.handle.destroy())
        .await
        .expect("the first destroy answers");
    let report = match first_drive {
        Err(crate::runtime::handle::MobDestroyError::Incomplete { report }) => report,
        other => panic!(
            "the first destroy did not stop incomplete: {:?}",
            other.map(|_| ()).map_err(|error| error.to_string())
        ),
    };
    assert_eq!(
        report.reloaded_members,
        vec![rig.identity.clone()],
        "the first destroy did not reload the first member before it stopped: {:?}",
        report.errors
    );
    assert!(
        report
            .errors
            .iter()
            .any(|error| error.contains(&second.identity.to_string())),
        "the first destroy did not stop at the second member: {:?}",
        report.errors
    );
    let seated = rig
        .handle
        .get_member(&rig.identity)
        .await
        .expect("the roster answers");
    assert!(
        seated.is_some(),
        "the stopped destroy removed the member it had reloaded"
    );

    if wake_between {
        // A reloaded member takes a turn again once its host has released
        // and woken it, as the row of a reloaded member above does.
        rig.release_and_wake().await;
        let turn = rig.a_turn("a turn between the two drives").await;
        assert!(
            turn.is_ok(),
            "the member released and woken between the two drives took no turn: {turn:?}"
        );
    }
    rig.the_writer_loses_and_regains_its_fence().await;

    let second_drive = tokio::time::timeout(WAIT, rig.handle.destroy())
        .await
        .expect("the second destroy answers");
    assert!(
        second_drive.is_ok(),
        "the destroy asked again did not complete: {:?}",
        second_drive
            .as_ref()
            .map(|_| ())
            .map_err(ToString::to_string)
    );
    let mob_id = rig.handle.mob_id().clone();
    drop(rig.handle);
    await_supervisor_route_release(&mob_id).await;
}

// A destroy that stopped incomplete after it reloaded a member over another
// registration's row leaves that member seated, on the registration the
// reload built, with its binding as the reload left it. The destroy asked
// again completes. In the second row the host releases and wakes the member
// between the two drives, as it does for any reloaded member, and the member
// takes a turn; the destroy then completes as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destroy_stopped_at_its_second_member_completes_when_asked_again_as_it_is() {
    a_destroy_stopped_at_its_second_member_completes_when_asked_again(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destroy_stopped_at_its_second_member_completes_when_asked_again_after_a_wake() {
    a_destroy_stopped_at_its_second_member_completes_when_asked_again(true).await;
}

// The state a teardown leaves when its deadline ends while it asks the
// reload again without the operation, and the reload goes on to replace the
// registration: the registration is replaced over another registration's
// row, and nothing told the mob. The rows reach it by a reload that tells
// the mob nothing. The member's binding then still names the registry of the
// registration that went, and an operation the registration in its place
// does not hold. The two rows below are the retirement and the destroy from
// that state: each goes through.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_whose_reload_told_the_mob_nothing_is_retired() {
    let rig = Rig::open().await;
    rig.a_reload_replaces_the_registration_and_tells_the_mob_nothing()
        .await;

    let refusal = rig.teardown_refusal(Teardown::Retirement).await;
    assert_eq!(
        refusal, None,
        "the retirement did not go through for a member whose reload told the mob nothing"
    );
    let left = rig
        .handle
        .get_member(&rig.identity)
        .await
        .expect("the roster answers");
    assert!(
        left.is_none(),
        "the retired member is still in the roster: {left:?}"
    );
    rig.leave_after(Teardown::Retirement).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_whose_members_reload_told_the_mob_nothing_is_destroyed() {
    let rig = Rig::open().await;
    rig.a_reload_replaces_the_registration_and_tells_the_mob_nothing()
        .await;

    let refusal = rig.teardown_refusal(Teardown::Destroy).await;
    assert_eq!(
        refusal, None,
        "the destroy did not go through for a mob whose member's reload told the mob nothing"
    );
    rig.leave_after(Teardown::Destroy).await;
}

// The discard before an exact unregister, asked directly, over another
// registration's row. The shutdown's way to that discard reads no binding
// afterwards, so a shutdown row cannot tell what the discard leaves on the
// member's binding. This row binds the member's session in an operations
// adapter of its own, as the mob's adapter binds it, and asks the discard
// with that adapter: it answers the successor it published, and the
// capture of the member's binding answers that its operation was left at
// the reload, by the record on the registry the binding names.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_discard_before_an_unregister_goes_on_over_another_registrations_row() {
    use crate::runtime::ops_adapter::{MobOpsAdapter, ReloadRequiredSessionBindingCapture};
    use crate::runtime::provisioner::{DegradedUnregisterStep, MemberSessionDisposalArc};
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    let registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> = rig
        .machine
        .ops_lifecycle_registry(&rig.session_id)
        .await
        .expect("the member's runtime has an operations registry");
    let own = Arc::new(MobOpsAdapter::new());
    own.bind_session_registry(rig.session_id.clone(), rig.session_id.clone(), registry)
        .expect("the row's adapter binds the member's session as the mob's adapter does");
    match own
        .capture_reload_required_session_binding_witness(&rig.session_id)
        .expect("the row's adapter captures the binding")
    {
        ReloadRequiredSessionBindingCapture::Witnessed(witness) => assert_eq!(
            witness.operation_id(),
            &operation.id,
            "the row's premise: the binding names the member's operation"
        ),
        _ => panic!("the row's premise: the row's adapter witnesses the member's operation"),
    }
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    rig.the_store_holds_an_operations_row_of_another_epoch()
        .await;
    let registration = rig
        .machine
        .current_session_registration_witness(&rig.session_id)
        .await
        .expect("the member's runtime is registered");

    let step = MemberSessionDisposalArc::discard_degraded_registration_first(
        &rig.machine,
        Some(&own),
        &registration,
        None,
        Instant::now() + WAIT,
    )
    .await;
    let answered = match &step {
        DegradedUnregisterStep::Replaced { .. } => "the successor it published".to_string(),
        DegradedUnregisterStep::Unchanged => "unchanged".to_string(),
        DegradedUnregisterStep::HandedOver => "handed over".to_string(),
        DegradedUnregisterStep::TimedOut => "timed out".to_string(),
        DegradedUnregisterStep::Failed(reason) => format!("failed: {reason}"),
    };
    assert!(
        matches!(step, DegradedUnregisterStep::Replaced { .. }),
        "the discard before an unregister did not replace the registration: {answered}"
    );
    assert!(
        matches!(
            own.capture_reload_required_session_binding_witness(&rig.session_id)
                .expect("the row's adapter captures the binding"),
            ReloadRequiredSessionBindingCapture::OperationLeftAtReload
        ),
        "the capture of the member's binding does not answer that its operation was left at the reload"
    );
    rig.close().await;
}

/// The body of a guard row: another writer committed in the realm while
/// this one was stopped, and `verb` is asked. The realm is lost, so no
/// generation opens and no stored row is adopted: the verb is refused, the
/// member's registration stands, and the host store's heads are what they
/// were.
async fn a_teardown_is_refused_on_a_realm_another_writer_committed_in(verb: Teardown) {
    let rig = Rig::open().await;
    rig.an_outage_ends_with_the_realm_lost_to_another_writer()
        .await;
    let before = rig.host_heads().await;

    let refusal = rig.teardown_refusal(verb).await;
    println!("the {verb:?} on a realm another writer committed in answered: {refusal:?}");
    assert!(
        refusal.is_some(),
        "the {verb:?} went through on a realm another writer committed in"
    );
    assert_eq!(
        rig.host_heads().await,
        before,
        "the refused {verb:?} landed a batch in the host store"
    );
    assert!(
        rig.machine
            .current_session_registration_witness(&rig.session_id)
            .await
            .is_some(),
        "the refused {verb:?} removed the member's registration"
    );
}

// GUARDS, green before the change that lets a teardown take another
// registration's row: where another writer committed in the realm while this
// one was stopped, the stored rows are not this writer's own, and no
// teardown touches them. The writer's re-acquire loses the realm, a lost
// realm opens no generation, and each verb is refused before any stored row
// is adopted. The three rows are the retirement, the destroy and the
// shutdown: they reach the reload at three different places. Each leaves its
// mob as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retirement_is_refused_on_a_realm_another_writer_committed_in() {
    a_teardown_is_refused_on_a_realm_another_writer_committed_in(Teardown::Retirement).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destroy_is_refused_on_a_realm_another_writer_committed_in() {
    a_teardown_is_refused_on_a_realm_another_writer_committed_in(Teardown::Destroy).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_is_refused_on_a_realm_another_writer_committed_in() {
    a_teardown_is_refused_on_a_realm_another_writer_committed_in(Teardown::Shutdown).await;
}

// A refusal the teardown does not read stays a failure of the step that met
// it, and is not taken for a recovery that is repair-blocked. The store
// holds the member's operation id under another source, which the reload
// cannot keep and which no teardown reads: the shutdown ends at the reload
// it could not make, and does not go on to unregister the registration it
// could not replace, whose handle the store refuses. The row leaves its mob
// as it is: in this state it cannot be shut down, which is what the row
// pins.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_ends_at_a_reload_refused_for_another_kind_or_source() {
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    rig.an_outage_leaves_the_member_in_need_of_a_reload().await;
    rig.the_store_holds_the_members_operation_id_under_another_source(&operation)
        .await;

    let shut_down = tokio::time::timeout(WAIT, rig.handle.shutdown())
        .await
        .expect("the shutdown answers");
    let refusal = match shut_down {
        Ok(()) => panic!("a shutdown went on over an operation id held under another source"),
        Err(refusal) => refusal,
    };
    let text = refusal.to_string();
    assert!(
        text.contains(&format!(
            "durability-reload discard of runtime session {} failed",
            rig.session_id
        )) && text.contains("cannot keep operation")
            && text.contains("another kind or source")
            && !text.contains("repair-blocked"),
        "the shutdown did not end at the reload it could not make: {text}"
    );
    assert!(
        rig.machine
            .current_session_registration_witness(&rig.session_id)
            .await
            .is_some(),
        "the shutdown unregistered the registration it could not replace"
    );
    assert!(
        rig.machine
            .durability_reload_required(&rig.session_id)
            .await
            .is_some(),
        "the refused shutdown left the member without its wait for a reload"
    );
}

// A joining caller receives the leader's refusal. It says nothing about
// the operation this member asked to retain, even in the same session.
async fn disposal_preserves_its_operation_on_an_unrelated_refusal(
    refusal: meerkat_runtime::ReloadOperationRefusal,
) {
    use crate::runtime::provisioner::disposal_reload_test_hooks as disposal;
    let rig = Rig::open().await;
    let operation = rig.member_operation().await;
    let unrelated = meerkat_core::ops_lifecycle::OperationId::new();
    assert_ne!(unrelated, operation.id);
    disposal::answer_next_boundary_reload_as(&rig.session_id, unrelated, refusal);
    let destroyed = tokio::time::timeout(WAIT, rig.handle.destroy())
        .await
        .expect("the destroy answers");
    assert!(!disposal::boundary_reload_answer_is_armed(&rig.session_id));
    assert!(
        destroyed.is_err(),
        "a refusal about another operation cannot justify dropping the member's operation"
    );
    assert_eq!(rig.member_operation().await.id, operation.id);
    tokio::time::timeout(WAIT, rig.handle.destroy())
        .await
        .expect("the second destroy answers")
        .expect("a new attempt settles the member's own operation");
    rig.leave_after(Teardown::Destroy).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disposal_does_not_drop_its_operation_when_another_one_ended() {
    disposal_preserves_its_operation_on_an_unrelated_refusal(
        meerkat_runtime::ReloadOperationRefusal::Ended,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disposal_does_not_drop_its_operation_when_another_one_changed_epoch() {
    disposal_preserves_its_operation_on_an_unrelated_refusal(
        meerkat_runtime::ReloadOperationRefusal::AnotherEpoch,
    )
    .await;
}
