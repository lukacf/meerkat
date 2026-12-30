#![cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
//! What a host store's refusal of a poisoned scope does to a mob over a real
//! host store realm and the real persistent session service, in one process.
//! The host store is the reference in-memory one behind a host whose
//! commits, renews and acquires a row controls; the runtime store is the host
//! store adapter over a realm of it; the session service is the persistent
//! one over that runtime store, with a model double that answers text.
//!
//! A row poisons one scope as a deployment's store does: the host refuses
//! the batch of one write to a session's runtime scope after the store's
//! memory changed, so the realm refuses that scope and keeps its fence. The
//! store recovers the scope once its writer lost the fence and holds it again
//! under a higher token, at the next call through the store that needs the
//! scope.
//!
//! The rows of `poisoned_scope_rows`, `retryable_restore_rows` and
//! `declared_apply_rows` refuse the same reads at the mob's session service
//! double, with the store's typed error, one read at a time. These rows ask
//! what the real service hands the mob, where the store refuses every read
//! of the scope at once: the mob's own read of a session's resume authority;
//! a released member's wake, with and without a resume view, and a stopped
//! mob's lift; what an identity's entry reads meanwhile; and the declared
//! apply, for an identity that comes back to its archived session and for
//! one seated for the first time.

use super::*;
use crate::machines::mob_machine as dsl;
use crate::runtime::{
    DeclaredEntry, DeclaredEntryOutcome, DeclaredRoster, DeclaredRosterOutcome, IdentityEntryRead,
    MemberWakeRetryableKind, UnlistedEntryOutcome,
};
use meerkat_core::host_store::{
    AcquireMode, CommitBatch, FenceGrant, FenceTiming, FenceToken, HeadPage, HostStore,
    HostStoreError, Row, RowIndex, ScopeKind, ScopeName, ScopeRef, VersionedHead,
};
use meerkat_runtime::LogicalRuntimeId;
use meerkat_runtime::RuntimeStore as _;
use meerkat_runtime::store::RuntimeStoreError;
use meerkat_runtime::store::spi::{SpiRealm, SpiRealmConfig, SpiRuntimeStore};

/// Bound on one step of a row: it only turns a hang into a failure.
const STEP: Duration = Duration::from_mins(1);

type Service = meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>;

/// What a row makes the host do.
#[derive(Default)]
struct HostControl {
    /// How many of the next commits the host refuses.
    refused_commits: AtomicUsize,
    /// The next renew never answers.
    hang_next_renew: AtomicBool,
    /// Every acquire answers `Unavailable`.
    acquires_fail: AtomicBool,
}

/// The reference in-memory host store, on a 1 s renew interval and a 3 s
/// lease, whose commits, renews and acquires follow `control`. Its reads
/// always answer.
struct RefusingHost {
    inner: meerkat_store_conformance::InMemoryHostStore,
    control: Arc<HostControl>,
}

#[async_trait]
impl HostStore for RefusingHost {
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

/// Answers every request with text.
struct TextClient;

#[async_trait]
impl meerkat_client::LlmClient for TextClient {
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
                delta: "answered over the realm".to_string(),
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

/// A host store realm over a [`RefusingHost`], its runtime store, and the
/// persistent session service over that store.
struct RealRealm {
    _root: tempfile::TempDir,
    control: Arc<HostControl>,
    host: Arc<RefusingHost>,
    realm: Arc<SpiRealm>,
    runtime_store: Arc<SpiRuntimeStore>,
    service: Arc<Service>,
}

impl RealRealm {
    async fn open() -> Self {
        let root = tempfile::Builder::new()
            .prefix("meerkat-poisoned-scope-realm-")
            .tempdir()
            .expect("fixture storage in the system temp dir");
        let root_path = root.path().canonicalize().expect("absolute fixture root");
        for directory in ["config", "runtime", "project", "context"] {
            std::fs::create_dir_all(root_path.join(directory)).expect("fixture root");
        }
        let control = Arc::new(HostControl::default());
        let host = Arc::new(RefusingHost {
            inner: meerkat_store_conformance::InMemoryHostStore::with_fence_timing(
                FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(3))
                    .expect("a 1 s renew interval on a 3 s lease"),
            ),
            control: Arc::clone(&control),
        });
        let realm = SpiRealm::open(
            Arc::clone(&host) as Arc<dyn HostStore>,
            SpiRealmConfig {
                renew_timeout: Duration::from_secs(1),
                ..SpiRealmConfig::default()
            },
        )
        .await
        .expect("the realm opens");
        let runtime_store = Arc::new(
            SpiRuntimeStore::open(Arc::clone(&realm))
                .await
                .expect("the runtime store opens"),
        );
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
        // The model double is the service's only client: no row reaches a
        // provider.
        builder.default_llm_client = Some(Arc::new(TextClient));
        let service = Arc::new(Service::new(
            builder,
            16,
            Arc::new(MemoryStore::new()),
            Arc::clone(&runtime_store) as Arc<dyn meerkat_runtime::RuntimeStore>,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        ));
        Self {
            _root: root,
            control,
            host,
            realm,
            runtime_store,
            service,
        }
    }

    /// Poison `runtime`'s scope: the host refuses the batch of one write to
    /// it after the store's memory changed, so the realm refuses the scope
    /// and its writer keeps its fence. Answers the token the writer holds.
    async fn poison(&self, runtime: &LogicalRuntimeId) -> FenceToken {
        let held = self.realm.fence();
        self.control.refused_commits.store(1, Ordering::SeqCst);
        let store: &dyn meerkat_runtime::RuntimeStore = self.runtime_store.as_ref();
        let written = store
            .compare_and_swap_runtime_delivery_authority(
                runtime,
                None,
                meerkat_runtime::store::RuntimeDeliveryAuthorityRecord::from_parts(
                    1,
                    br#"{"state":1}"#.to_vec(),
                ),
                None,
            )
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
        let unspent = self.control.refused_commits.swap(0, Ordering::SeqCst);
        assert!(
            written.is_err()
                && unspent == 0
                && self.runtime_store.refuses_runtime_until_reopen(runtime)
                && self.realm.lease_is_live(),
            "the row's premise: the host refused the write's batch ({written:?}, {unspent} \
             refusal(s) left unspent), the realm refuses the runtime's scope ({}) and its writer \
             keeps its fence ({})",
            self.runtime_store.refuses_runtime_until_reopen(runtime),
            self.realm.lease_is_live()
        );
        held
    }

    /// The writer loses its fence (one renew never answers and every acquire
    /// fails), the lease it held at the store runs out, and it acquires the
    /// fence again under a token higher than `held`. From then on the store
    /// recovers a poisoned scope at the next call through it that needs the
    /// scope.
    async fn writer_loses_and_regains_its_fence(&self, held: FenceToken) {
        self.control.acquires_fail.store(true, Ordering::SeqCst);
        self.control.hang_next_renew.store(true, Ordering::SeqCst);
        tokio::time::timeout(STEP, async {
            while self.realm.lease_is_live() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the writer loses its fence");
        // The lease the writer held at the store runs out before it asks
        // again.
        tokio::time::sleep(Duration::from_millis(3500)).await;
        self.host.inner.lapse_fence_leases();
        self.control.acquires_fail.store(false, Ordering::SeqCst);
        tokio::time::timeout(STEP, async {
            while !(self.realm.lease_is_live() && self.realm.fence() > held) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the writer holds its fence again under a higher token");
        assert_eq!(
            self.realm.realm_poisoned(),
            None,
            "the realm itself is not lost"
        );
    }
}

/// What an observation of a session's resume authority through the mob's
/// bridge answered, in words: served, the store's own refusal of a poisoned
/// scope (and whether a restore retries it), or anything else with its text.
fn observation_in_words(
    observed: Result<crate::runtime::session_service::SessionResumeAuthority, SessionError>,
) -> String {
    match observed {
        Ok(_) => "served".to_string(),
        Err(SessionError::Store(source)) => {
            let poisoned = source
                .downcast_ref::<RuntimeStoreError>()
                .is_some_and(RuntimeStoreError::is_poisoned_scope_refusal);
            let retried = crate::runtime::builder::restore_error_is_retryable(
                &MobError::SessionError(SessionError::Store(source)),
            );
            format!(
                "a store error; the store's refusal of a poisoned scope: {poisoned}; a restore \
                 retries it: {retried}"
            )
        }
        Err(other) => format!("not a store error: {other}"),
    }
}

/// The mob's bridge to the persistent session service hands the mob a real
/// store's refusal typed. The observation of a session's resume authority,
/// read through the bridge while the realm refuses the session's runtime
/// scope as poisoned, answers the store's own refusal, which a restore
/// retries. Before, the bridge answered an internal agent error with the
/// store's text inside it, which a restore reads as final. Once the writer
/// holds its fence again the same observation is served.
///
/// The bridge is the read of a session's resume authority for the explicit
/// resume's work path, the identity reconcile and the declared apply's
/// revival seat, the warm revival, the revalidation after the runtime's
/// prepare, a failed resume's rollback and a reload's durable probe. This
/// row drives the read itself, over the real realm and the real service; a
/// wake's resume verdict and a lift's metadata probe go through the session
/// service's own reads first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_bridge_hands_the_mob_a_really_poisoned_scopes_refusal_typed() {
    use crate::runtime::session_service::MobSessionService;

    let realm = RealRealm::open().await;
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let observe = || async {
        observation_in_words(
            MobSessionService::observe_session_resume_authority(
                realm.service.as_ref(),
                &session_id,
            )
            .await,
        )
    };

    let before = observe().await;
    let held = realm.poison(&runtime_id).await;
    let refused = observe().await;
    realm.writer_loses_and_regains_its_fence(held).await;
    let after = observe().await;

    assert_eq!(
        (before.as_str(), refused.as_str(), after.as_str()),
        (
            "served",
            "a store error; the store's refusal of a poisoned scope: true; a restore retries \
             it: true",
            "served"
        ),
        "the observation of the session's resume authority through the bridge: before the \
         scope is poisoned, while the realm refuses it, and once the writer holds its fence \
         again"
    );
}

/// A mob over `realm`'s session service whose two profiles are turn-driven
/// and name the model the service's model double answers for. The owed
/// retry's backoff starts at 200 ms. The mob declares no comms identity
/// source: a seat takes the root the real service reports, the one its
/// factory keeps a member's key pair under.
async fn mob_over(
    realm: &RealRealm,
    label: &str,
    configure: impl FnOnce(MobBuilder) -> MobBuilder,
) -> MobHandle {
    let mut definition = with_unique_mob_id(sample_definition(), label);
    for role in ["lead", "worker"] {
        let profile = definition
            .profiles
            .get_mut(&ProfileName::from(role))
            .and_then(ProfileBinding::as_inline_mut)
            .expect("an inline profile");
        profile.model = "gpt-5.5".to_string();
        profile.runtime_mode = crate::MobRuntimeMode::TurnDriven;
    }
    configure(
        MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(realm.service.clone())
            .with_default_llm_client(Arc::new(TextClient))
            .with_member_wake_retry_backoff(Duration::from_millis(200), Duration::from_millis(400)),
    )
    .create()
    .await
    .expect("create the mob")
}

/// [`mob_over`] with one member spawned live from the "lead" profile, and
/// the member's session.
async fn mob_with_a_member(
    realm: &RealRealm,
    label: &str,
    configure: impl FnOnce(MobBuilder) -> MobBuilder,
) -> (MobHandle, AgentIdentity, SessionId) {
    let handle = mob_over(realm, label, configure).await;
    let identity = AgentIdentity::from(format!("member-{}", Uuid::new_v4().simple()));
    handle
        .spawn_spec(SpawnMemberSpec::new("lead", identity.clone()))
        .await
        .expect("spawn the member");
    let session_id = handle
        .resolve_bridge_session_id(&identity)
        .await
        .expect("a session-backed member");
    (handle, identity, session_id)
}

/// Release `identity`: it is dormant on its durable session and its
/// registration is closed, so its next wake is a restore.
async fn release(handle: &MobHandle, identity: &AgentIdentity) {
    tokio::time::timeout(STEP, handle.release_member(identity))
        .await
        .expect("the release answers")
        .expect("the member is released");
    assert_eq!(
        handle.member_materialization_for_test(identity),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the row's premise: the released member is dormant"
    );
}

/// What a wake of `identity` answered and left, while the store refuses the
/// member's scope: (the wake ended with the retryable refusal, the member is
/// dormant, it is not broken, it carries no restore failure, its status
/// reads `store_refused`).
async fn refused_wake(
    handle: &MobHandle,
    identity: &AgentIdentity,
) -> (bool, bool, bool, bool, bool) {
    let answer = tokio::time::timeout(STEP, handle.ensure_member_live(identity))
        .await
        .expect("the wake answers");
    let status = tokio::time::timeout(STEP, handle.member_status(identity))
        .await
        .expect("the status read answers")
        .expect("the member's status");
    (
        matches!(
            &answer,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                ..
            })
        ),
        handle.member_materialization_for_test(identity)
            == Some(dsl::MemberMaterializationPhase::Dormant),
        status.status != crate::runtime::handle::MobMemberStatus::Broken,
        status.error.is_none(),
        status.preview_unavailable
            == Some(crate::runtime::handle::MemberPreviewUnavailable::StoreRefused),
    )
}

/// Wake `identity` as often as it takes within 30 s: whether a wake built
/// it, and each different refusal on the way.
async fn woken_until_built(handle: &MobHandle, identity: &AgentIdentity) -> (bool, Vec<String>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut refusals: Vec<String> = Vec::new();
    loop {
        match tokio::time::timeout(STEP, handle.ensure_member_live(identity)).await {
            Ok(Ok(())) => return (true, refusals),
            Ok(Err(error)) => {
                let text = error.to_string();
                if refusals.last() != Some(&text) {
                    refusals.push(text);
                }
            }
            Err(_) => refusals.push("nothing within the bound".to_string()),
        }
        if tokio::time::Instant::now() >= deadline {
            return (false, refusals);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// One bounded turn of `identity`, in words: "served", or what happened.
async fn turn(handle: &MobHandle, identity: &AgentIdentity) -> String {
    let spec = BoundedResultSpec::new("poisoned-scope-realm", 4096).expect("bounded result spec");
    match handle
        .start_work_for_identity_bounded(
            identity.clone(),
            WorkSpec::new("answer once", WorkOrigin::Internal),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
    {
        Ok(turn) => match tokio::time::timeout(STEP, turn.wait_bounded(spec)).await {
            Ok(Ok(_)) => "served".to_string(),
            Ok(Err(error)) => format!("failed: {error}"),
            Err(_) => "did not answer".to_string(),
        },
        Err(error) => format!("not admitted: {error}"),
    }
}

/// Shut the row's mob down and wait for its supervisor route's release.
async fn end(handle: MobHandle) {
    let mob_id = handle.mob_id().clone();
    let _ = tokio::time::timeout(STEP, handle.shutdown()).await;
    drop(handle);
    await_supervisor_route_release(&mob_id).await;
}

/// A released member woken while the realm refuses its runtime scope as
/// poisoned is not broken: each wake ends with the retryable refusal, the
/// member stays dormant with no restore failure and reads `store_refused`.
/// Once the store's writer holds its fence again the store recovers the
/// scope, the next wake builds the member, and its turn is served. With
/// `configure` the mob is built with a spawn customizer, whose resume view
/// is one more read of the member's session before its restore.
///
/// Before the session service and the mob's bridge kept the store's refusal
/// typed, the first wake recorded the member broken, and it stayed broken
/// after the store had recovered the scope.
async fn a_released_member_is_woken_for_a_retry_and_built_once_the_store_recovers_its_scope(
    label: &str,
    configure: impl FnOnce(MobBuilder) -> MobBuilder,
) {
    let realm = RealRealm::open().await;
    let (handle, identity, session_id) = mob_with_a_member(&realm, label, configure).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    release(&handle, &identity).await;

    let held = realm.poison(&runtime_id).await;
    let refused = [
        refused_wake(&handle, &identity).await,
        refused_wake(&handle, &identity).await,
    ];
    realm.writer_loses_and_regains_its_fence(held).await;
    let (built, refusals) = woken_until_built(&handle, &identity).await;
    let served = if built {
        turn(&handle, &identity).await
    } else {
        "not asked: the member was not built".to_string()
    };

    assert_eq!(
        refused,
        [(true, true, true, true, true); 2],
        "(the wake ends with the retryable refusal, the member is dormant, it is not broken, \
         it carries no restore failure, its status reads store_refused) for each wake while \
         the realm refuses the member's scope"
    );
    assert!(
        built,
        "a wake builds the member once the store recovered its scope; refusals on the way: \
         {refusals:?}"
    );
    assert_eq!(served, "served", "the built member takes a turn");
    end(handle).await;
}

/// See [`a_released_member_is_woken_for_a_retry_and_built_once_the_store_recovers_its_scope`]:
/// a mob without a spawn customizer, whose restore first reads the member's
/// resume verdict.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_released_member_behind_a_really_poisoned_scope_is_retried_and_built_after_its_recovery()
{
    a_released_member_is_woken_for_a_retry_and_built_once_the_store_recovers_its_scope(
        "poisoned-realm-wake",
        |builder| builder,
    )
    .await;
}

/// See [`a_released_member_is_woken_for_a_retry_and_built_once_the_store_recovers_its_scope`]:
/// a mob with a spawn customizer, whose restore first reads the member's
/// resume view.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_released_member_with_a_resume_view_behind_a_really_poisoned_scope_is_retried_and_built_after_its_recovery()
 {
    a_released_member_is_woken_for_a_retry_and_built_once_the_store_recovers_its_scope(
        "poisoned-realm-wake-view",
        |builder| builder.with_spawn_member_customizer(Arc::new(SpawnOnlyRecorder::default())),
    )
    .await;
}

/// The lift of a stopped mob whose released member's runtime scope the realm
/// refuses as poisoned answers Ok and leaves that member dormant, not
/// broken: the lift's plan counts the member as holding work and wakes it,
/// and its restore meets the refusal. Nothing more is asked of the mob: once
/// the store's writer holds its fence again the mob's own owed retry builds
/// the member, and its turn is served.
///
/// Before the session service and the mob's bridge kept the store's refusal
/// typed, the lift answered the member's error and the member stayed broken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lifted_mobs_member_behind_a_really_poisoned_scope_is_built_by_its_own_retry_after_the_recovery()
 {
    let realm = RealRealm::open().await;
    let (handle, identity, session_id) =
        mob_with_a_member(&realm, "poisoned-realm-lift", |builder| builder).await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    release(&handle, &identity).await;
    tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("the stop answers")
        .expect("the mob stops");

    let held = realm.poison(&runtime_id).await;
    let lifted = tokio::time::timeout(STEP, handle.resume())
        .await
        .expect("the lift answers");
    let after_lift = tokio::time::timeout(STEP, handle.member_status(&identity))
        .await
        .expect("the status read answers")
        .expect("the member's status");
    let left = (
        lifted.map_err(|error| error.to_string()),
        after_lift.status != crate::runtime::handle::MobMemberStatus::Broken,
        after_lift.error,
    );
    realm.writer_loses_and_regains_its_fence(held).await;

    let mut published = handle.machine_state_watch_rx.clone();
    let member_id = dsl::AgentIdentity::from_domain(&identity);
    let built_by_its_own_retry = tokio::time::timeout(
        STEP,
        published.wait_for(|state| {
            state.member_materialization.get(&member_id)
                == Some(&dsl::MemberMaterializationPhase::Live)
        }),
    )
    .await
    .is_ok_and(|seen| seen.is_ok());
    let served = if built_by_its_own_retry {
        turn(&handle, &identity).await
    } else {
        "not asked: the member was not built".to_string()
    };

    assert_eq!(
        left,
        (Ok(()), true, None),
        "(the lift's answer, the member is not broken, its restore failure) right after the \
         lift, the realm still refusing the member's scope"
    );
    assert!(
        built_by_its_own_retry,
        "the mob's own retry builds the member once the store recovered its scope"
    );
    assert_eq!(served, "served", "the built member takes a turn");
    end(handle).await;
}

/// `name` declared as a turn-driven worker: it owes no kickoff, so an apply
/// seats it dormant.
fn declared(name: &str) -> DeclaredEntry {
    let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from(name));
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    DeclaredEntry::new(spec)
}

/// Apply `roster`; the pass itself succeeds.
async fn apply(handle: &MobHandle, roster: DeclaredRoster) -> DeclaredRosterOutcome {
    tokio::time::timeout(STEP, handle.apply_declared_roster(roster))
        .await
        .expect("the apply answers")
        .expect("the apply runs")
}

/// `identity`'s answer in `outcome`, in words: its seat with the seat's
/// session, the deferral for a store's refusal (and whether the store says
/// it is a poisoned scope's), or anything else with its text.
fn answer_in_words(outcome: &DeclaredRosterOutcome, identity: &AgentIdentity) -> String {
    match outcome.entries.get(identity) {
        None => "no answer".to_string(),
        Some(DeclaredEntryOutcome::Seated {
            session_id,
            history_unavailable: None,
        }) => format!("seated on {session_id}"),
        Some(DeclaredEntryOutcome::Seated {
            session_id,
            history_unavailable: Some(_),
        }) => format!("seated on {session_id}, its history unavailable"),
        Some(DeclaredEntryOutcome::Kept) => "kept".to_string(),
        Some(DeclaredEntryOutcome::Deferred {
            reason: MobError::SessionError(SessionError::Store(source)),
        }) => format!(
            "deferred for a store error; the store's refusal of a poisoned scope: {}",
            source
                .downcast_ref::<RuntimeStoreError>()
                .is_some_and(RuntimeStoreError::is_poisoned_scope_refusal)
        ),
        Some(DeclaredEntryOutcome::Deferred { reason }) => format!("deferred: {reason}"),
        Some(DeclaredEntryOutcome::Failed { error }) => format!("failed: {error}"),
        Some(other) => format!("another answer: {other:?}"),
    }
}

/// Whether `identity` is a member of the mob.
async fn is_member(handle: &MobHandle, identity: &AgentIdentity) -> bool {
    handle
        .list_members()
        .await
        .iter()
        .any(|member| &member.agent_identity == identity)
}

/// Where `identity`'s entry stands, in words, or what `identity` is when it
/// is no entry.
fn entry_in_words(handle: &MobHandle, identity: &AgentIdentity) -> String {
    match handle
        .identity_entry(identity)
        .expect("the entry read answers")
    {
        IdentityEntryRead::Entry(view) => format!("an entry, {:?}", view.standing),
        IdentityEntryRead::NotAnEntry { worker: None } => "no entry and no member".to_string(),
        IdentityEntryRead::NotAnEntry { worker: Some(_) } => {
            "no entry, a worker member".to_string()
        }
        IdentityEntryRead::Unreadable { .. } => "an unreadable entry".to_string(),
        IdentityEntryRead::Removed => "removed".to_string(),
    }
}

/// The retryable kind `identity`'s entry reads for its member's last wake,
/// or that `identity` is no entry.
fn entry_wake_retrying(
    handle: &MobHandle,
    identity: &AgentIdentity,
) -> Result<Option<MemberWakeRetryableKind>, &'static str> {
    match handle
        .identity_entry(identity)
        .expect("the entry read answers")
    {
        IdentityEntryRead::Entry(view) => Ok(view.wake_retrying),
        IdentityEntryRead::NotAnEntry { .. }
        | IdentityEntryRead::Unreadable { .. }
        | IdentityEntryRead::Removed => Err("not an entry"),
    }
}

/// Apply `roster`, which seats the declared `identity`, and wake it: its
/// first wake creates its session through the service's real factory.
/// Answers the session once the mob recorded the epoch of the member's
/// registration, after which a release or a retirement of the woken member
/// is honoured.
async fn seated_and_woken(
    handle: &MobHandle,
    roster: DeclaredRoster,
    identity: &AgentIdentity,
) -> SessionId {
    let seated = apply(handle, roster).await;
    let Some(DeclaredEntryOutcome::Seated { session_id, .. }) = seated.entries.get(identity) else {
        panic!("the row's premise: the declared identity is seated: {seated:?}");
    };
    let session_id = session_id.clone();
    tokio::time::timeout(STEP, handle.ensure_member_live(identity))
        .await
        .expect("the wake answers")
        .expect("the row's premise: the seated member wakes over the real factory");
    let key = dsl::AgentIdentity::from_domain(identity);
    let mut published = handle.machine_state_watch_rx.clone();
    let registered = tokio::time::timeout(
        STEP,
        published.wait_for(|state| {
            state
                .member_materialization_epoch
                .get(&key)
                .is_some_and(Option::is_some)
        }),
    )
    .await
    .is_ok_and(|seen| seen.is_ok());
    assert!(
        registered,
        "the row's premise: the mob records the epoch of the woken member's registration"
    );
    session_id
}

/// The declared apply over the real realm, for an identity that comes back
/// to its archived session. An identity is seated and woken: its first wake
/// creates its session through the service's real factory. It is then
/// unlisted, which retires its member and archives the session, and the
/// realm refuses that session's runtime scope as poisoned. Listed again, the
/// identity is deferred, not failed and not seated on a fresh session, and
/// the record of its archived session is kept. Over the real service the
/// refusal is met by the apply's own read of the role the archived session
/// was last built under, before the identity is declared and before any seat
/// is prepared, so the deferred identity stays as the unlisting left it, no
/// entry and no member. Once the store's writer holds its fence again the
/// next apply seats the identity on its archived session, with its history,
/// and its member wakes there and takes a turn.
///
/// Before the session service kept the store's refusal typed and a restore's
/// class took a poisoned scope's refusal as one that a later call gets past,
/// the apply failed the identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_identity_behind_a_really_poisoned_scope_is_deferred_and_seated_again_after_the_recovery()
 {
    let realm = RealRealm::open().await;
    let handle = mob_over(&realm, "poisoned-realm-apply", |builder| builder).await;
    let revived = AgentIdentity::from("revived");
    let bystander = AgentIdentity::from("bystander");
    let revived_key = dsl::AgentIdentity::from_domain(&revived);
    let roster = || DeclaredRoster::complete([declared("revived"), declared("bystander")]);

    let session_id = seated_and_woken(&handle, roster(), &revived).await;
    let archived = dsl::SessionId::from_domain(&session_id);
    // Unlisted: its member is retired and its session archived.
    let mut published = handle.machine_state_watch_rx.clone();
    let unlisted = apply(&handle, DeclaredRoster::complete([declared("bystander")])).await;
    let retired = matches!(
        unlisted.unlisted.get(&revived),
        Some(UnlistedEntryOutcome::Retired)
    );
    let recorded = tokio::time::timeout(
        STEP,
        published.wait_for(|state| {
            state.identity_entry_archived_sessions.get(&revived_key) == Some(&archived)
        }),
    )
    .await
    .is_ok_and(|seen| seen.is_ok());
    assert!(
        retired && recorded,
        "the row's premise: the unlisted identity's member is retired ({retired}) and the mob \
         records its archived session ({recorded}): {unlisted:?}"
    );

    let held = realm
        .poison(&LogicalRuntimeId::for_session(&session_id))
        .await;
    let refused = apply(&handle, roster()).await;
    let seated_while_refused = is_member(&handle, &revived).await;
    let record_kept = handle
        .machine_state_watch_rx
        .borrow()
        .identity_entry_archived_sessions
        .get(&revived_key)
        == Some(&archived);
    let while_refused = (
        answer_in_words(&refused, &revived),
        seated_while_refused,
        entry_in_words(&handle, &revived),
        record_kept,
        answer_in_words(&refused, &bystander),
    );

    realm.writer_loses_and_regains_its_fence(held).await;
    let recovered = apply(&handle, roster()).await;
    let seated_again = answer_in_words(&recovered, &revived);
    let woken = tokio::time::timeout(STEP, handle.ensure_member_live(&revived))
        .await
        .expect("the wake answers")
        .map_err(|error| error.to_string());
    let served = if woken.is_ok() {
        turn(&handle, &revived).await
    } else {
        "not asked: the member did not wake".to_string()
    };

    assert_eq!(
        (while_refused, (seated_again, woken, served)),
        (
            (
                "deferred for a store error; the store's refusal of a poisoned scope: true"
                    .to_string(),
                false,
                "no entry and no member".to_string(),
                true,
                "kept".to_string(),
            ),
            (
                format!("seated on {session_id}"),
                Ok(()),
                "served".to_string()
            ),
        ),
        "first, for the apply while the realm refuses the archived session's scope: (the \
         identity's answer, whether it is seated, where its entry stands, whether the record \
         of its archived session is kept, the bystander's answer); then, once the writer holds \
         its fence again: (the identity's answer, its member's wake, its turn). The refused \
         apply: {refused:?}. The apply after the recovery: {recovered:?}"
    );
    end(handle).await;
}

/// The declared apply over the real realm, for an identity seated for the
/// first time: the one production path on which the mob's own read of a
/// session's resume authority is the first read to meet the store's refusal.
/// The realm refuses, as poisoned, the runtime scope of the session the
/// identity's fresh seat names (the scope of a session no build created yet,
/// as a refused first write to it leaves it). The apply declares the
/// identity and prepares its seat, and the preparation's first read of the
/// session is that read: the store's own refusal reaches the apply typed,
/// so the identity is deferred, an entry whose seat stays owed. Once the
/// store's writer holds its fence again the next apply seats it on that
/// session, and its member's first wake creates the session and takes a
/// turn.
///
/// Before the mob's read kept the store's refusal typed, it answered an
/// internal agent error with the refusal in its text, and the apply failed
/// the identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_identitys_first_seat_behind_a_really_poisoned_scope_is_deferred_and_seated_after_the_recovery()
 {
    let realm = RealRealm::open().await;
    let handle = mob_over(&realm, "poisoned-realm-seat", |builder| builder).await;
    let seated_first = AgentIdentity::from("first-seat");
    let bystander = AgentIdentity::from("bystander");
    let roster = || DeclaredRoster::complete([declared("first-seat"), declared("bystander")]);
    let session_id = crate::runtime::dormant_seat::fresh_seat_session_id(
        handle.mob_id(),
        handle.incarnation(),
        &seated_first,
        Generation::new(0),
    );

    let held = realm
        .poison(&LogicalRuntimeId::for_session(&session_id))
        .await;
    let refused = apply(&handle, roster()).await;
    let seated_while_refused = is_member(&handle, &seated_first).await;
    let while_refused = (
        answer_in_words(&refused, &seated_first),
        seated_while_refused,
        entry_in_words(&handle, &seated_first),
        matches!(
            refused.entries.get(&bystander),
            Some(DeclaredEntryOutcome::Seated { .. })
        ),
    );

    realm.writer_loses_and_regains_its_fence(held).await;
    let recovered = apply(&handle, roster()).await;
    let seated = answer_in_words(&recovered, &seated_first);
    let woken = tokio::time::timeout(STEP, handle.ensure_member_live(&seated_first))
        .await
        .expect("the wake answers")
        .map_err(|error| error.to_string());
    let served = if woken.is_ok() {
        turn(&handle, &seated_first).await
    } else {
        "not asked: the member did not wake".to_string()
    };

    assert_eq!(
        (while_refused, (seated, woken, served)),
        (
            (
                "deferred for a store error; the store's refusal of a poisoned scope: true"
                    .to_string(),
                false,
                "an entry, Unseated(SeatOwed)".to_string(),
                true,
            ),
            (
                format!("seated on {session_id}"),
                Ok(()),
                "served".to_string()
            ),
        ),
        "first, for the apply while the realm refuses the scope of the session the fresh seat \
         names: (the identity's answer, whether it is seated, where its entry stands, whether \
         the bystander is seated); then, once the writer holds its fence again: (the \
         identity's answer, its member's wake, its turn). The refused apply: {refused:?}. The \
         apply after the recovery: {recovered:?}"
    );
    end(handle).await;
}

/// What a host reads of a declared identity whose member's restore meets a
/// really poisoned scope. The identity is seated, woken and released, and
/// the realm then refuses its session's runtime scope as poisoned. A wake
/// ends with the retryable refusal and leaves the member dormant with no
/// restore failure; the member's status reads `store_refused`; and the
/// identity's entry reads the retryable kind of its member's last wake,
/// `resume_gate_unavailable`. Once the store's writer holds its fence again
/// a wake builds the member, and the entry reads none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_identitys_entry_reads_resume_gate_unavailable_while_its_scope_is_really_poisoned()
 {
    let realm = RealRealm::open().await;
    let handle = mob_over(&realm, "poisoned-realm-entry", |builder| builder).await;
    let member = AgentIdentity::from("declared");
    let session_id = seated_and_woken(
        &handle,
        DeclaredRoster::complete([declared("declared")]),
        &member,
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    release(&handle, &member).await;
    let before = entry_wake_retrying(&handle, &member);

    let held = realm.poison(&runtime_id).await;
    let refused = refused_wake(&handle, &member).await;
    let while_refused = entry_wake_retrying(&handle, &member);
    realm.writer_loses_and_regains_its_fence(held).await;
    let (built, refusals) = woken_until_built(&handle, &member).await;
    let once_built = entry_wake_retrying(&handle, &member);

    assert_eq!(
        (before, refused, while_refused, built, once_built),
        (
            Ok(None),
            (true, true, true, true, true),
            Ok(Some(MemberWakeRetryableKind::ResumeGateUnavailable)),
            true,
            Ok(None),
        ),
        "(the entry's retryable kind before the scope is poisoned; what the refused wake \
         answered and left: the retryable refusal, dormant, not broken, no restore failure, \
         status store_refused; the entry's kind while the realm refuses the scope; whether a \
         wake built the member after the recovery; the entry's kind once built); refusals on \
         the way: {refusals:?}"
    );
    end(handle).await;
}
