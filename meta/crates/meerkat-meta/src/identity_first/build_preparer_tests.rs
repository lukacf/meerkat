//! Rows for Meta's member build preparation (design rows R109-R112, R121):
//! the hold of a build that comes before the identity runtime is composed,
//! the composition that publishes and releases it, the inline preparation of
//! a registered identity's build after it, the typed refusal of a failed
//! preparation, and the tool record each reported build writes.
//!
//! Core's request and report types are Core's to construct, so these rows
//! drive the preparer's own decision methods with the values Core hands it;
//! the rows that run a mob end to end live in the integration tests.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use meerkat_core::types::SessionId;
use meerkat_mob::{MemberBuildPreparationRefusal, MemberBuildPrepared, MemberIdentityManagement};

use super::{IdentityBuildPreparer, PUBLISHED_ONCE_COMPOSED};
use crate::identity_first::bridge::{
    BridgeAdmissionError, BridgeDelivery, BridgeError, MemberRuntimeBinding, ResumeSessionOutcome,
    SessionBridge,
};
use crate::identity_first::contracts::AgentCustomizer;
use crate::identity_first::core_test_bridge::bind_live;
use crate::identity_first::core_test_members::CoreTestMembers;
use crate::identity_first::customizer_tools::CustomizerToolRegistry;
use crate::identity_first::local_lease::LocalLeaseProvider;
use crate::identity_first::local_store::LocalContinuityStore;
use crate::identity_first::{
    AgentAddressability, AgentBuildContext, AgentBuildDraft, AgentIdentity, AgentRuntimeId,
    CustomizerError, DurabilityPolicy, DurableAgentSpec, IdentityRuntime, IdentityRuntimeConfig,
    IdentityRuntimeError, SessionSnapshot,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn identity(name: &str) -> AgentIdentity {
    AgentIdentity::parse(name).expect("valid identity")
}

fn member_of(identity: &AgentIdentity) -> meerkat_mob::AgentIdentity {
    crate::member_comms_id::mob_member_id(identity.as_str())
}

fn spec(identity: &AgentIdentity) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: identity.clone(),
        profile: meerkat_mob::ProfileName::from("personal"),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    }
}

fn management(
    answer: MemberIdentityManagement,
) -> impl std::future::Future<Output = Result<MemberIdentityManagement, meerkat_mob::MobError>> + Send
{
    std::future::ready(Ok(answer))
}

/// A host customizer that counts its builds, records the context of each,
/// sets `label` on the draft when it has one, and fails when `refuse` is
/// set.
#[derive(Default)]
struct CountingCustomizer {
    builds: AtomicUsize,
    contexts: Mutex<Vec<AgentBuildContext>>,
    refuse: Option<fn() -> CustomizerError>,
    label: Option<(&'static str, &'static str)>,
}

#[async_trait::async_trait]
impl AgentCustomizer for CountingCustomizer {
    async fn customize_build(
        &self,
        context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        draft: &mut AgentBuildDraft,
    ) -> Result<(), CustomizerError> {
        self.builds.fetch_add(1, Ordering::SeqCst);
        if let Some((key, value)) = self.label {
            draft.labels.insert(key.to_string(), value.to_string());
        }
        self.contexts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(context.clone());
        match self.refuse {
            Some(refusal) => Err(refusal()),
            None => Ok(()),
        }
    }
}

/// Core holding members live, and recording each run-start hold release
/// the identity runtime asks for. It holds the `ToolsNotPublished` run
/// starts of the members a row stages (Core stages that hold when its
/// preparer answers `HoldUntilReleased`), until a release.
#[derive(Default)]
struct HoldingCore {
    core: CoreTestMembers,
    released: Mutex<Vec<String>>,
    /// The members whose run starts Core holds for unpublished tools.
    held: Mutex<std::collections::BTreeSet<String>>,
    /// How many times the identity runtime asked Core to seat the
    /// identities owed their seat.
    owed_seat_asks: std::sync::atomic::AtomicUsize,
}

impl HoldingCore {
    fn released(&self) -> Vec<String> {
        self.released
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Core stages `member`'s `ToolsNotPublished` hold, as its build does
    /// after the preparer answered `HoldUntilReleased`.
    fn stage_hold(&self, member: &meerkat_mob::AgentIdentity) {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(member.to_string());
    }
}

#[async_trait::async_trait]
impl SessionBridge for HoldingCore {
    async fn seat_created_identities_owed_their_seat(
        &self,
    ) -> Result<Vec<AgentIdentity>, BridgeError> {
        self.owed_seat_asks.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }

    async fn create_session(
        &self,
        identity: &AgentIdentity,
        _spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
    ) -> Result<MemberRuntimeBinding, BridgeError> {
        Err(BridgeError::Mob(format!(
            "{identity}: a build preparation creates no member"
        )))
    }

    async fn resume_session(
        &self,
        identity: &AgentIdentity,
        _spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
        _session_id: &SessionId,
        _resume_from_role: Option<&meerkat_mob::ProfileName>,
    ) -> Result<ResumeSessionOutcome, BridgeError> {
        Err(BridgeError::Mob(format!(
            "{identity}: a build preparation resumes no session"
        )))
    }

    async fn live_member(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<MemberRuntimeBinding>, BridgeError> {
        self.core.live_member(identity)
    }

    async fn member_binding_history(
        &self,
    ) -> Result<meerkat_mob::MemberBindingHistory, BridgeError> {
        self.core.history()
    }

    async fn identity_entry(
        &self,
        identity: &crate::identity_first::AgentIdentity,
    ) -> Result<crate::identity_first::CoreIdentityEntry, crate::identity_first::BridgeError> {
        Ok(self.core.identity_entry(identity, false))
    }

    async fn deliver_admitted(
        &self,
        runtime_id: &AgentRuntimeId,
        _delivery: BridgeDelivery,
    ) -> Result<SessionId, BridgeError> {
        Err(BridgeError::Mob(format!(
            "{runtime_id}: a build preparation delivers nothing"
        )))
    }

    async fn checkpoint_session(
        &self,
        runtime_id: &AgentRuntimeId,
        _session_id: &SessionId,
    ) -> Result<SessionSnapshot, BridgeError> {
        Err(BridgeError::Mob(format!(
            "{runtime_id}: a build preparation checkpoints nothing"
        )))
    }

    async fn retire_member(&self, runtime_id: &AgentRuntimeId) -> Result<(), BridgeError> {
        self.core.retire(runtime_id);
        Ok(())
    }

    async fn release_member_run_starts_for_published_tools(
        &self,
        member_id: &meerkat_mob::AgentIdentity,
    ) -> Result<(), BridgeError> {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(member_id.as_str());
        self.released
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(member_id.to_string());
        Ok(())
    }

    fn members_holding_run_starts_for_published_tools(
        &self,
    ) -> Result<Vec<meerkat_mob::AgentIdentity>, BridgeError> {
        Ok(self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|member| meerkat_mob::AgentIdentity::from(member.as_str()))
            .collect())
    }

    async fn apply_declared_roster(
        &self,
        roster: crate::identity_first::DeclaredRosterRequest,
    ) -> Result<crate::identity_first::DeclaredRosterAnswer, crate::identity_first::BridgeError>
    {
        Ok(crate::identity_first::DeclaredRosterAnswer::kept_for(
            &roster,
        ))
    }
}

/// An identity runtime over `core` with `customizer` installed and a
/// customizer tool registry, as a composition that composes one has it.
async fn runtime_with(
    core: &Arc<HoldingCore>,
    customizer: Option<Arc<CountingCustomizer>>,
) -> Result<(Arc<IdentityRuntime>, Arc<CustomizerToolRegistry>), Box<dyn std::error::Error>> {
    let runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
        lease_provider: Arc::new(LocalLeaseProvider::new()),
        runtime_instance_id: "build-preparation-rows".to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: Some(core.clone()),
        default_timeout: None,
    }));
    let registry = CustomizerToolRegistry::new();
    runtime
        .set_customizer_tool_registry(Some(Arc::clone(&registry)))
        .await;
    runtime
        .set_agent_customizer(customizer.map(|customizer| customizer as Arc<dyn AgentCustomizer>))
        .await;
    Ok((runtime, registry))
}

/// R111: a member Core builds before the identity runtime exists is held
/// (`HoldUntilReleased`, Core stages `ToolsNotPublished`), and the hold is
/// pending on the runtime once the preparer is bound to it.
#[tokio::test]
async fn r111_a_build_before_the_runtime_is_bound_is_held_and_pending_on_the_runtime_at_bind()
-> TestResult {
    let alice = identity("personal:alice");
    let preparer = IdentityBuildPreparer::new(true);
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            None,
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::HoldUntilReleased));

    // Core stages the hold with the build.
    let core = Arc::new(HoldingCore::default());
    core.stage_hold(&member_of(&alice));
    let (runtime, _registry) = runtime_with(&core, None).await?;
    preparer.bind(&runtime, None).await;
    let pending = runtime
        .customizer_tools_pending_for(&alice)?
        .ok_or("the held build is pending on the runtime")?;
    assert_eq!(pending.reason, PUBLISHED_ONCE_COMPOSED);
    Ok(())
}

/// R111: the composition (the roster's registration) publishes each held
/// member's customizer tools with the runtime's real context, releases its
/// run-start hold exactly once, and clears its pending record; a later
/// composition releases nothing again.
#[tokio::test]
async fn r111_the_composition_publishes_a_held_member_and_releases_its_hold_once() -> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    bind_live(
        &core.core,
        &alice,
        &meerkat_mob::ProfileName::from("personal"),
        1,
        Some(SessionId::new()),
    )?;
    let customizer = Arc::new(CountingCustomizer::default());
    let (runtime, registry) = runtime_with(&core, Some(Arc::clone(&customizer))).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;

    // Bound, not composed yet: the build is held, and Core stages the hold.
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::HoldUntilReleased));
    core.stage_hold(&member_of(&alice));
    assert_eq!(customizer.builds.load(Ordering::SeqCst), 0);

    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    runtime.compose_member_builds().await;

    assert_eq!(customizer.builds.load(Ordering::SeqCst), 1);
    assert_eq!(registry.ensure(&alice).generation(), 1, "published once");
    assert_eq!(core.released(), vec![member_of(&alice).to_string()]);
    assert!(runtime.customizer_tools_pending_for(&alice)?.is_none());
    let contexts = customizer
        .contexts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        contexts[0].active_peers,
        vec![alice.clone()],
        "the composition builds with the registered roster, never an empty context"
    );

    runtime.compose_member_builds().await;
    assert_eq!(
        core.released().len(),
        1,
        "a later composition releases nothing"
    );
    Ok(())
}

/// A build context the identity runtime issues carries that runtime's own
/// services: the mob handle the runtime was built with is the one the host's
/// customizer is given. The callback bridge names a member's mob from it, so
/// an identity runtime built for a mob makes every build it issues name
/// that mob.
#[tokio::test]
async fn a_build_context_carries_the_services_of_the_identity_runtime_that_issues_it() -> TestResult
{
    let dir = tempfile::tempdir()?;
    let definition = meerkat_mob::MobDefinition::from_toml(
        "[mob]\nid = \"build-context-services\"\n\n[profiles.personal]\nmodel = \"gpt-5.5\"\n",
    )
    .expect("mob definition");
    let mob = crate::MobRuntime::bootstrap(
        crate::MobBootstrapSpec::ephemeral(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            dir.path().to_path_buf(),
            4,
            None,
        )
        .expect("bootstrap spec"),
    )
    .await
    .expect("bootstrap runtime");

    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    bind_live(
        &core.core,
        &alice,
        &meerkat_mob::ProfileName::from("personal"),
        1,
        Some(SessionId::new()),
    )?;
    let customizer = Arc::new(CountingCustomizer::default());
    let runtime = Arc::new(
        IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "build-context-services".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core.clone()),
            default_timeout: None,
        })
        .with_runtime_services(crate::identity_first::AgentRuntimeServices::new(
            mob.handle(),
        )),
    );
    runtime
        .set_customizer_tool_registry(Some(CustomizerToolRegistry::new()))
        .await;
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::HoldUntilReleased));
    core.stage_hold(&member_of(&alice));
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    runtime.compose_member_builds().await;

    let contexts = customizer
        .contexts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(contexts.len(), 1, "the composition built the held member");
    let named = contexts[0]
        .runtime_services
        .mob_handle()
        .map(|mob| mob.mob_id().to_string());
    assert_eq!(
        named.as_deref(),
        Some("build-context-services"),
        "the context carries the mob handle the identity runtime was built with"
    );
    Ok(())
}

/// R109: once the runtime is composed, a registered identity's build is
/// prepared inline: the host builds once, its tools are published before
/// Core's provision, and nothing is held or released.
#[tokio::test]
async fn r109_after_the_composition_a_registered_identity_is_prepared_inline_and_never_held()
-> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let customizer = Arc::new(CountingCustomizer::default());
    let (runtime, registry) = runtime_with(&core, Some(Arc::clone(&customizer))).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    runtime.compose_member_builds().await;

    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    assert_eq!(customizer.builds.load(Ordering::SeqCst), 1);
    assert_eq!(registry.ensure(&alice).generation(), 1);
    assert!(
        core.released().is_empty(),
        "an inline preparation holds nothing"
    );
    assert!(runtime.customizer_tools_pending_for(&alice)?.is_none());
    Ok(())
}

/// The seat of an identity whose record is its row is composed from the
/// host's build step once per build, and only once the identity runtime is
/// composed. Before that every build is refused retryable, a fresh spawn's
/// (a seat the mob's start owes the identity) as a wake's: the seat is left
/// untouched, the customizer does not run, and nothing is built from the
/// row alone. The preparer's composition reports itself once.
/// After it the customizer runs once, the draft is lowered onto the seat
/// (its context and instructions; its labels, which are the seat's own),
/// and the build's preparation that follows answers without running the
/// customizer again. A failed customizer refuses the seat retryable. A
/// customizer that sets a label the seat does not carry refuses it for
/// good: the refusal names the label key and the remedy, never the value,
/// and the identity's status holds the reason.
#[tokio::test]
async fn a_store_owned_seat_is_composed_once_per_build_once_the_runtime_is_composed() -> TestResult
{
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let customizer = Arc::new(CountingCustomizer::default());
    let (runtime, _registry) = runtime_with(&core, Some(Arc::clone(&customizer))).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    let lowered = || {
        let mut seat = meerkat_mob::SpawnMemberSpec::host_root("personal", member_of(&alice))
            .with_created_custody(true);
        seat.labels = Some(BTreeMap::from([(
            "custody".to_string(),
            "store".to_string(),
        )]));
        seat.context = Some(serde_json::json!({"row": "context"}));
        seat.model_override = Some("an-earlier-build".to_string());
        seat
    };
    let resumed = || {
        let mut seat = lowered();
        seat.launch_mode = meerkat_mob::launch::MemberLaunchMode::Resume {
            bridge_session_id: SessionId::new(),
            resume_from_role: None,
        };
        seat
    };

    // Bound, not composed yet: there is no host step to run, so no build
    // of the member is admitted, fresh or resumed.
    let mut fresh = lowered();
    assert_eq!(
        preparer.compose_store_owned_seat(&mut fresh).await,
        Err(MemberBuildPreparationRefusal::Retryable {
            reason: super::SEAT_COMPOSED_ONCE_COMPOSED.to_string(),
        }),
        "a fresh spawn's seat is refused for now: the identity stays owed its seat"
    );
    assert_eq!(
        (fresh.context.clone(), fresh.model_override.clone()),
        (lowered().context, lowered().model_override),
        "the refused seat is left as Core lowered it"
    );
    let mut wake = resumed();
    assert!(
        matches!(
            preparer.compose_store_owned_seat(&mut wake).await,
            Err(MemberBuildPreparationRefusal::Retryable { .. })
        ),
        "a wake's seat is refused for now"
    );
    assert_eq!(customizer.builds.load(Ordering::SeqCst), 0);
    assert_eq!(
        core.owed_seat_asks.load(Ordering::SeqCst),
        0,
        "nothing asks Core to seat an owed identity before the composition"
    );

    runtime
        .register(DurableAgentSpec {
            labels: BTreeMap::from([("custody".to_string(), "store".to_string())]),
            context: Some(serde_json::json!({"host": "context"})),
            additional_instructions: vec!["Answer for the desk.".to_string()],
            ..spec(&alice)
        })
        .await
        .expect("the identity registers");
    runtime.compose_member_builds().await;
    assert!(
        !preparer.compose(),
        "the runtime's composition composed the preparer: a later one is not the first"
    );
    runtime.compose_member_builds().await;
    assert_eq!(
        core.owed_seat_asks.load(Ordering::SeqCst),
        1,
        "the first composition asks Core once to seat the identities owed their seat, and \
         a later one does not ask again"
    );

    let mut seat = resumed();
    assert_eq!(preparer.compose_store_owned_seat(&mut seat).await, Ok(()));
    assert_eq!(customizer.builds.load(Ordering::SeqCst), 1);
    assert_eq!(seat.context, Some(serde_json::json!({"host": "context"})));
    assert_eq!(
        seat.additional_instructions,
        Some(vec!["Answer for the desk.".to_string()])
    );
    assert_eq!(
        seat.model_override, None,
        "no override is kept from an earlier build: the draft names no model"
    );
    assert_eq!(
        seat.labels,
        lowered().labels,
        "the draft's labels are the seat's own"
    );
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    assert_eq!(
        customizer.builds.load(Ordering::SeqCst),
        1,
        "the build's preparation does not run the customizer again"
    );

    // A build whose seat was not composed first is prepared as before.
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    assert_eq!(customizer.builds.load(Ordering::SeqCst), 2);

    // A failed customizer refuses the seat, retryable.
    runtime
        .set_agent_customizer(Some(Arc::new(CountingCustomizer {
            refuse: Some(|| CustomizerError::BuildFailed("the host is down".to_string())),
            ..CountingCustomizer::default()
        }) as Arc<dyn AgentCustomizer>))
        .await;
    let mut seat = resumed();
    let refused = preparer.compose_store_owned_seat(&mut seat).await;
    let Err(MemberBuildPreparationRefusal::Retryable { reason }) = refused else {
        return Err(format!("expected a retryable refusal, got {refused:?}").into());
    };
    assert!(reason.contains("the host is down"), "{reason}");

    // A customizer that sets a label the seat does not carry refuses the
    // seat for good, and the seat is left as Core lowered it.
    let labelling = Arc::new(CountingCustomizer {
        label: Some(("host_tier", "host-secret-gold")),
        ..CountingCustomizer::default()
    });
    runtime
        .set_agent_customizer(Some(Arc::clone(&labelling) as Arc<dyn AgentCustomizer>))
        .await;
    let mut seat = resumed();
    let refused = preparer.compose_store_owned_seat(&mut seat).await;
    let Err(MemberBuildPreparationRefusal::Final { reason }) = refused else {
        return Err(format!("expected a refusal for good, got {refused:?}").into());
    };
    assert!(
        reason.contains("added [host_tier]")
            && reason.contains("row")
            && !reason.contains("host-secret-gold"),
        "the refusal names the label key and the remedy, never the value: {reason}"
    );
    assert_eq!(labelling.builds.load(Ordering::SeqCst), 1);
    assert_eq!(
        runtime
            .customizer_tools_pending_for(&alice)?
            .map(|pending| pending.reason),
        Some(reason),
        "the identity's status holds the refusal's reason"
    );
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    assert_eq!(
        labelling.builds.load(Ordering::SeqCst),
        2,
        "a refused composition leaves no answer for a later preparation to take"
    );
    Ok(())
}

/// R112: a preparation whose host build fails is refused retryable (the
/// member stays dormant), and the customizer's failure is recorded with its
/// typed reason: a delivery Core refused for the build preparation's retry
/// (`BuildPreparationRetry`) reports the host's failure, typed, never a
/// generic retry.
#[tokio::test]
async fn r112_a_failed_preparation_is_refused_retryable_and_a_delivery_reports_it_typed()
-> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let customizer = Arc::new(CountingCustomizer {
        refuse: Some(|| CustomizerError::BuildFailed("the host is down".to_string())),
        ..CountingCustomizer::default()
    });
    let (runtime, _registry) = runtime_with(&core, Some(customizer)).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    runtime.compose_member_builds().await;

    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    let Err(MemberBuildPreparationRefusal::Retryable { reason }) = prepared else {
        return Err(format!("expected a retryable refusal, got {prepared:?}").into());
    };
    assert!(reason.contains("the host is down"), "{reason}");

    let refused = runtime.admission_error(
        &alice,
        BridgeAdmissionError::MemberWakeRefused {
            identity: member_of(&alice),
            refusal: meerkat_mob::MemberWakeRefusal::BuildPreparationRetry,
            detail: "build preparation retry".to_string(),
        },
    );
    match refused {
        IdentityRuntimeError::IdentityWakeRetryable { detail, .. } => {
            assert!(detail.contains("the host is down"), "{detail}");
        }
        other => return Err(format!("expected the recorded reason, got {other:?}").into()),
    }
    Ok(())
}

/// After the composition, a member of an identity the roster does not list
/// is held until the roster pass retires it, while a host-adopted
/// identity's member is not Meta's to hold.
#[tokio::test]
async fn an_unlisted_identitys_member_is_held_and_a_host_adopted_one_is_prepared() -> TestResult {
    let gone = identity("personal:gone");
    let adopted = identity("personal:adopted");
    let core = Arc::new(HoldingCore::default());
    let customizer = Arc::new(CountingCustomizer::default());
    let (runtime, _registry) = runtime_with(&core, Some(Arc::clone(&customizer))).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    runtime.compose_member_builds().await;

    let held = preparer
        .prepare_identity_member(
            &member_of(&gone),
            gone.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(held, Ok(MemberBuildPrepared::HoldUntilReleased));
    core.stage_hold(&member_of(&gone));
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&adopted),
            adopted.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::IntentManaged),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    assert_eq!(
        customizer.builds.load(Ordering::SeqCst),
        0,
        "no roster spec, no host build"
    );

    // A composition publishes nothing for the unlisted identity.
    runtime.compose_member_builds().await;
    assert!(runtime.customizer_tools_pending_for(&gone)?.is_some());
    assert!(core.released().is_empty());
    Ok(())
}

/// A member of an identity a host adopted is never held, before the runtime
/// is bound or before it is composed: no roster publication or retirement
/// covers it, so nothing would ever release the hold.
#[tokio::test]
async fn a_host_adopted_identitys_member_is_never_held_before_the_composition() -> TestResult {
    let adopted = identity("personal:adopted");
    let preparer = IdentityBuildPreparer::new(true);
    let unbound = preparer
        .prepare_identity_member(
            &member_of(&adopted),
            adopted.clone(),
            None,
            management(MemberIdentityManagement::IntentManaged),
        )
        .await;
    assert_eq!(unbound, Ok(MemberBuildPrepared::Prepared));

    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    preparer.bind(&runtime, None).await;
    let bound = preparer
        .prepare_identity_member(
            &member_of(&adopted),
            adopted.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::IntentManaged),
        )
        .await;
    assert_eq!(bound, Ok(MemberBuildPrepared::Prepared));
    assert!(
        runtime.customizer_tools_pending_for(&adopted)?.is_none(),
        "nothing is pending for a composition to release"
    );
    Ok(())
}

/// R121: every build Core reports is written to the identity's tool record,
/// sorted and deduplicated, with a record revision that counts the builds; a
/// report that arrives before the preparer is bound is written at the bind.
/// A composition without a customizer prepares every build at once.
#[tokio::test]
async fn r121_each_reported_build_is_recorded_and_a_report_before_the_bind_is_kept() -> TestResult {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let preparer = IdentityBuildPreparer::new(false);
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            None,
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(
        prepared,
        Ok(MemberBuildPrepared::Prepared),
        "nothing to publish, nothing held"
    );
    preparer
        .record_member_build(
            &member_of(&alice),
            session.clone(),
            vec![
                "search".to_string(),
                "fetch".to_string(),
                "search".to_string(),
            ],
        )
        .await;

    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    preparer.bind(&runtime, None).await;
    let record = runtime
        .last_built_tools(&alice)
        .await?
        .ok_or("the report before the bind is recorded at the bind")?;
    assert_eq!(record.session_id, session);
    assert_eq!(
        record.tools,
        vec!["fetch".to_string(), "search".to_string()]
    );
    assert_eq!(record.record_revision, 1);

    // The next build replaces the record; a build the preparer never
    // prepared as an identity's is not recorded.
    preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await
        .map_err(|refusal| refusal.reason().to_string())?;
    preparer
        .record_member_build(
            &member_of(&alice),
            session.clone(),
            vec!["fetch".to_string()],
        )
        .await;
    preparer
        .record_member_build(
            &member_of(&identity("personal:stranger")),
            session,
            vec!["other".to_string()],
        )
        .await;
    let record = runtime
        .last_built_tools(&alice)
        .await?
        .ok_or("the record stays")?;
    assert_eq!(record.tools, vec!["fetch".to_string()]);
    assert_eq!(record.record_revision, 2);
    assert!(
        runtime
            .last_built_tools(&identity("personal:stranger"))
            .await?
            .is_none()
    );
    Ok(())
}

/// A build Core reports without asking the preparer first (a spawn Core
/// commits live: an embodied seat, a held create) is still recorded for the
/// registered identity its member id names, so every built member has a
/// tool record; a member that is no registered identity's is not recorded.
/// The unregistered member's id names a well-formed identity, so only the
/// registration check keeps its build out of the records: a preparer that
/// recorded every member it could name would write it.
#[tokio::test]
async fn a_build_core_reports_unprepared_is_recorded_for_its_registered_identity() -> TestResult {
    let alice = identity("personal:alice");
    let unregistered = identity("personal:helper-1");
    let session = SessionId::new();
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");

    preparer
        .record_member_build(
            &member_of(&alice),
            session.clone(),
            vec!["search".to_string()],
        )
        .await;
    preparer
        .record_member_build(
            &member_of(&unregistered),
            session.clone(),
            vec!["other".to_string()],
        )
        .await;

    let record = runtime
        .last_built_tools(&alice)
        .await?
        .ok_or("the unprepared build of a registered identity is recorded")?;
    assert_eq!(record.session_id, session);
    assert_eq!(record.tools, vec!["search".to_string()]);
    assert!(
        runtime.last_built_tools(&unregistered).await?.is_none(),
        "the build of a member no registered identity names is not recorded"
    );
    Ok(())
}

/// A build preparation the host asked to retry and a host preparation Core
/// keeps for another cause (a first-boot row, a held role move) are told
/// apart by Core, and Meta answers each from Core's cause: a wake Core
/// refused `BuildPreparationRetry` reports the reason the host's customizer
/// failed with, typed, and a wake Core refused `HostPreparationPending`
/// reports Core's refusal, never a customizer failure the identity's last
/// preparation recorded.
///
/// RED before Meta read Core's cause: Meta typed `HostPreparationPending`
/// from its own record of refused preparations, so the first-boot wake
/// reported the customizer's failure, and the retry's refusal reported
/// nothing of it.
#[tokio::test]
async fn a_retryable_build_preparation_and_a_first_boot_request_are_told_apart_by_core()
-> TestResult {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let core = Arc::new(HoldingCore::default());
    let customizer = Arc::new(CountingCustomizer {
        refuse: Some(|| CustomizerError::BuildFailed("the host is down".to_string())),
        ..CountingCustomizer::default()
    });
    let (runtime, _registry) = runtime_with(&core, Some(customizer)).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    for identity in [&alice, &bob] {
        runtime
            .register(spec(identity))
            .await
            .expect("the identity registers");
    }
    runtime.compose_member_builds().await;
    // Both identities' last preparations failed.
    for identity in [&alice, &bob] {
        let prepared = preparer
            .prepare_identity_member(
                &member_of(identity),
                identity.clone(),
                Some(Arc::clone(&runtime)),
                management(MemberIdentityManagement::CommandDriven),
            )
            .await;
        assert!(
            matches!(
                prepared,
                Err(MemberBuildPreparationRefusal::Retryable { .. })
            ),
            "{identity}: {prepared:?}"
        );
    }
    let refused = |identity: &AgentIdentity, refusal: meerkat_mob::MemberWakeRefusal| {
        runtime.wake_error(
            identity,
            None,
            BridgeError::MemberWakeRefused {
                identity: member_of(identity),
                refusal,
                detail: format!("Core refused the wake: {}", refusal.as_str()),
            },
        )
    };

    // Core keeps alice's build preparation for its retry.
    match refused(
        &alice,
        meerkat_mob::MemberWakeRefusal::BuildPreparationRetry,
    ) {
        IdentityRuntimeError::IdentityWakeRetryable { detail, .. } => {
            assert!(detail.contains("the host is down"), "{detail}");
        }
        other => return Err(format!("alice reports her customizer's failure: {other:?}").into()),
    }
    // Core keeps bob's host preparation for his first-boot row.
    match refused(&bob, meerkat_mob::MemberWakeRefusal::HostPreparationPending) {
        IdentityRuntimeError::IdentityWakeRetryable { detail, .. } => {
            assert!(
                !detail.contains("the host is down"),
                "bob's first-boot preparation is no customizer failure: {detail}"
            );
            assert!(detail.contains("host_preparation_pending"), "{detail}");
        }
        other => return Err(format!("bob reports Core's refusal: {other:?}").into()),
    }
    Ok(())
}

/// The composition publishes and releases the members Core holds for
/// unpublished customizer tools, as Core reads them
/// (`members_holding_run_starts`): a member this identity runtime never
/// held itself (Core held its build before the runtime existed) is
/// published once and released, and a later composition releases nothing.
///
/// RED before Meta read Core's held members: the composition published only
/// the members its own record named, so this member stayed held.
#[tokio::test]
async fn the_composition_releases_the_members_core_holds_for_unpublished_tools() -> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    bind_live(
        &core.core,
        &alice,
        &meerkat_mob::ProfileName::from("personal"),
        1,
        Some(SessionId::new()),
    )?;
    core.stage_hold(&member_of(&alice));
    let customizer = Arc::new(CountingCustomizer::default());
    let (runtime, registry) = runtime_with(&core, Some(Arc::clone(&customizer))).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    assert_eq!(
        runtime
            .customizer_tools_pending_for(&alice)?
            .map(|pending| pending.reason),
        Some(PUBLISHED_ONCE_COMPOSED.to_string()),
        "the status reads Core's hold"
    );

    runtime.compose_member_builds().await;
    assert_eq!(customizer.builds.load(Ordering::SeqCst), 1);
    assert_eq!(registry.ensure(&alice).generation(), 1, "published once");
    assert_eq!(core.released(), vec![member_of(&alice).to_string()]);
    assert!(runtime.customizer_tools_pending_for(&alice)?.is_none());

    runtime.compose_member_builds().await;
    assert_eq!(
        core.released().len(),
        1,
        "a later composition releases nothing"
    );
    Ok(())
}

/// A fresh seat of the member of `identity`, an identity whose record is its
/// row, as Core lowers it for a spawn.
fn fresh_store_owned_seat(identity: &AgentIdentity) -> meerkat_mob::SpawnMemberSpec {
    let mut seat = meerkat_mob::SpawnMemberSpec::host_root("personal", member_of(identity))
        .with_created_custody(true);
    seat.labels = Some(BTreeMap::from([(
        "custody".to_string(),
        "store".to_string(),
    )]));
    seat.context = Some(serde_json::json!({"row": "context"}));
    seat
}

/// A deferred preparer (a composition that learns only when its host
/// completes the bootstrap whether it composes an agent customizer) has
/// three states. Undecided, it refuses every build of the member of an
/// identity whose record is its row, a fresh spawn's seat as a wake's,
/// retryable, with a reason that names the two calls that complete the
/// bootstrap, and leaves the seat untouched. Decided without a customizer,
/// by the one call that makes that decision, it lets every seat through as
/// Core lowered it. Decided with a customizer afterwards, by a later
/// identity bootstrap that finds one, it is the preparer of a composition
/// that composes one: bound and not composed yet, it refuses the seat until
/// the composition. A preparer created decided is never undecided.
#[tokio::test]
async fn a_deferred_preparer_refuses_a_store_owned_seat_until_its_composition_decides() -> TestResult
{
    let alice = identity("personal:alice");
    let preparer = IdentityBuildPreparer::deferred();

    // Undecided: the host has not completed the bootstrap.
    let mut fresh = fresh_store_owned_seat(&alice);
    let refused = preparer.compose_store_owned_seat(&mut fresh).await;
    assert_eq!(
        refused,
        Err(MemberBuildPreparationRefusal::Retryable {
            reason: super::SEAT_COMPOSED_ONCE_BOOTSTRAP_COMPLETED.to_string(),
        }),
        "an undecided preparer refuses a fresh seat for now: the identity stays owed its seat"
    );
    assert!(
        super::SEAT_COMPOSED_ONCE_BOOTSTRAP_COMPLETED
            .contains("UnifiedRuntime::install_and_bootstrap_identity_first_context")
            && super::SEAT_COMPOSED_ONCE_BOOTSTRAP_COMPLETED
                .contains("UnifiedRuntime::activate_without_identity_context"),
        "the refusal names the two calls that complete the bootstrap"
    );
    assert_eq!(
        (fresh.context.clone(), fresh.labels.clone()),
        (
            fresh_store_owned_seat(&alice).context,
            fresh_store_owned_seat(&alice).labels
        ),
        "the refused seat is left as Core lowered it"
    );
    let mut wake = fresh_store_owned_seat(&alice);
    wake.launch_mode = meerkat_mob::launch::MemberLaunchMode::Resume {
        bridge_session_id: SessionId::new(),
        resume_from_role: None,
    };
    assert_eq!(
        preparer.compose_store_owned_seat(&mut wake).await,
        Err(MemberBuildPreparationRefusal::Retryable {
            reason: super::SEAT_COMPOSED_ONCE_BOOTSTRAP_COMPLETED.to_string(),
        }),
        "an undecided preparer refuses a wake's seat for now too: the member stays dormant"
    );

    // Decided without a customizer, once.
    assert!(
        preparer.decide_without_customizer(),
        "the first decision is made by this call"
    );
    assert!(
        !preparer.decide_without_customizer(),
        "a second decision is not the first: its caller seats nothing again"
    );
    let mut fresh = fresh_store_owned_seat(&alice);
    assert_eq!(
        preparer.compose_store_owned_seat(&mut fresh).await,
        Ok(()),
        "a composition with no customizer lets the fresh seat through as Core lowered it"
    );
    assert_eq!(fresh.context, fresh_store_owned_seat(&alice).context);
    let mut wake = fresh_store_owned_seat(&alice);
    wake.launch_mode = meerkat_mob::launch::MemberLaunchMode::Resume {
        bridge_session_id: SessionId::new(),
        resume_from_role: None,
    };
    assert_eq!(
        preparer.compose_store_owned_seat(&mut wake).await,
        Ok(()),
        "a composition with no customizer lets a wake's seat through too"
    );

    // A later identity bootstrap that finds a customizer decides for it.
    let core = Arc::new(HoldingCore::default());
    let customizer = Arc::new(CountingCustomizer::default());
    let (runtime, _registry) = runtime_with(&core, Some(Arc::clone(&customizer))).await?;
    preparer.bind_publishing(&runtime, None).await;
    assert!(preparer.publishes_tools());
    assert!(
        !preparer.decide_without_customizer(),
        "a preparer decided for a customizer is not decided without one"
    );
    let mut fresh = fresh_store_owned_seat(&alice);
    assert_eq!(
        preparer.compose_store_owned_seat(&mut fresh).await,
        Err(MemberBuildPreparationRefusal::Retryable {
            reason: super::SEAT_COMPOSED_ONCE_COMPOSED.to_string(),
        }),
        "bound and not composed yet, the seat waits for the composition"
    );
    assert_eq!(customizer.builds.load(Ordering::SeqCst), 0);

    // A preparer created decided is never undecided.
    for publishes in [false, true] {
        let decided = IdentityBuildPreparer::new(publishes);
        assert!(
            !decided.decide_without_customizer(),
            "a preparer created decided keeps its decision"
        );
    }
    let mut fresh = fresh_store_owned_seat(&alice);
    assert_eq!(
        IdentityBuildPreparer::new(false)
            .compose_store_owned_seat(&mut fresh)
            .await,
        Ok(()),
        "a composition that knew from the start that it has no customizer refuses nothing"
    );
    Ok(())
}

/// The identity bootstrap of a composition that learns only there whether
/// it composes an agent customizer
/// (`MemberBuildWiring::bind_at_identity_bootstrap` over a deferred wiring).
/// Before it the wiring's preparer refuses a fresh seat of an identity
/// whose record is its row. A bootstrap that finds no customizer decides
/// that there is none and asks Core once to seat the identities owed their
/// seat; a second one decides nothing and asks nothing again. A later
/// bootstrap that finds a customizer makes the preparer publishing and asks
/// nothing itself: the runtime's first composition asks, once, as on any
/// composition with a customizer.
#[tokio::test]
async fn a_deferred_wiring_decides_once_and_asks_core_once_to_seat_the_owed_identities()
-> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    let context = crate::identity_first::IdentityFirstRuntimeContext::new(
        Arc::clone(&runtime),
        Arc::new(crate::identity_first::MutableRosterProvider::new(Vec::new())),
        None,
        None,
        None,
    );
    let wiring = crate::gateway_wiring::MemberBuildWiring::deferred();
    let preparer = Arc::clone(
        wiring
            .preparer()
            .ok_or("a deferred wiring has a preparer")?,
    );

    let mut fresh = fresh_store_owned_seat(&alice);
    assert!(
        matches!(
            preparer.compose_store_owned_seat(&mut fresh).await,
            Err(MemberBuildPreparationRefusal::Retryable { .. })
        ),
        "before the identity bootstrap the fresh seat is refused for now"
    );
    assert_eq!(core.owed_seat_asks.load(Ordering::SeqCst), 0);

    // No customizer is declared, installed or carried by the context.
    wiring.bind_at_identity_bootstrap(&context, None).await?;
    assert_eq!(
        core.owed_seat_asks.load(Ordering::SeqCst),
        1,
        "the bootstrap that decides there is no customizer asks Core once to seat the identities \
         owed their seat"
    );
    assert!(!preparer.publishes_tools());
    let mut fresh = fresh_store_owned_seat(&alice);
    assert_eq!(preparer.compose_store_owned_seat(&mut fresh).await, Ok(()));
    wiring.bind_at_identity_bootstrap(&context, None).await?;
    assert_eq!(
        core.owed_seat_asks.load(Ordering::SeqCst),
        1,
        "a second identity bootstrap with no customizer asks nothing again"
    );

    // A later identity bootstrap finds a customizer installed on the
    // runtime.
    runtime
        .set_agent_customizer(Some(
            Arc::new(CountingCustomizer::default()) as Arc<dyn AgentCustomizer>
        ))
        .await;
    wiring.bind_at_identity_bootstrap(&context, None).await?;
    assert!(
        preparer.publishes_tools(),
        "a later identity bootstrap that finds a customizer decides for it"
    );
    assert_eq!(
        core.owed_seat_asks.load(Ordering::SeqCst),
        1,
        "that bootstrap asks nothing itself"
    );
    runtime.compose_member_builds().await;
    runtime.compose_member_builds().await;
    assert_eq!(
        core.owed_seat_asks.load(Ordering::SeqCst),
        2,
        "the runtime's first composition asks once, and a later one does not"
    );
    Ok(())
}

/// What a warm answers at once for a member inside a run
/// (`IdentityRuntime::tool_record_of_session`) is the tool record its
/// runtime remembers writing for the identity, when it is of the member's
/// session. It is never the record the store holds: another process over the
/// same store writes there too, and its record of the member's session is not
/// this runtime's. A record of another session and an identity the runtime
/// wrote no record for answer nothing, and no answer writes anything.
///
/// A runtime no build preparer is bound to remembers no record it writes:
/// nothing would tell it that the member is built again.
#[tokio::test]
async fn a_member_in_a_run_is_answered_only_the_tool_record_its_runtime_wrote() -> TestResult {
    use crate::runtime::PersistentMetadataStore;

    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    let store = Arc::new(crate::runtime::InMemoryMetadataStore::new());
    runtime.set_identity_records(
        Arc::clone(&store) as Arc<dyn PersistentMetadataStore>,
        "tool-record-rows".to_string(),
    );
    let session = SessionId::new();
    let tools = || vec!["search".to_string(), "lookup".to_string()];

    let unobserved = runtime.write_built_tools(&alice, &session, tools()).await?;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "no build preparer is bound: the runtime remembers no record it writes"
    );
    assert_eq!(
        runtime.last_built_tools(&alice).await?,
        Some(unobserved),
        "the record is written all the same"
    );

    let preparer = IdentityBuildPreparer::new(false);
    preparer.bind(&runtime, None).await;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "a record written before the preparer was bound is not remembered"
    );
    let written = runtime.write_built_tools(&alice, &session, tools()).await?;
    assert_eq!(
        written.tools,
        ["lookup".to_string(), "search".to_string()],
        "the record's tools are kept sorted"
    );
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        Some(written.clone()),
        "the record the runtime wrote for the member's session answers"
    );
    assert_eq!(
        runtime.tool_record_of_session(&alice, &SessionId::new()),
        None,
        "a record of another session is no answer for this one"
    );
    assert_eq!(
        runtime.tool_record_of_session(&identity("personal:bob"), &session),
        None,
        "no record written, no answer"
    );

    // Another writer of the same store records the member's session with
    // another tool list: the store holds that record, and the answer stays
    // the one this runtime wrote.
    let of_another_writer = crate::runtime::IdentityToolRecord {
        tools: vec!["a_tool_of_the_other_writer".to_string()],
        record_revision: written.record_revision + 1,
        published_at_ms: written.published_at_ms + 1,
        ..written.clone()
    };
    store.set_identity_tool_record(&of_another_writer).await?;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        Some(written),
        "the answer is the record this runtime wrote, not the one the store holds"
    );
    assert_eq!(
        runtime.last_built_tools(&alice).await?,
        Some(of_another_writer),
        "no answer wrote anything: the store is as the other writer left it"
    );
    assert_eq!(
        runtime.last_built_tools(&identity("personal:bob")).await?,
        None,
        "no record was made up"
    );
    Ok(())
}

/// A tool record written before a build of the identity's member was
/// prepared is not what the member offers once it is built again, so it is
/// no answer for that member in a run: the preparation of a build drops what
/// the runtime remembered, and the report of that build is remembered anew.
/// The store keeps the earlier record meanwhile, as `resolved_tools` answers
/// it for a dormant member.
#[tokio::test]
async fn a_record_written_before_the_members_latest_build_is_not_answered_for_a_member_in_a_run()
-> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    // A composition without an agent customizer: the preparation publishes
    // nothing, so only the build itself can change what is remembered.
    let preparer = IdentityBuildPreparer::new(false);
    preparer.bind(&runtime, None).await;
    let session = SessionId::new();

    // The member's first build: prepared, built, reported.
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    preparer
        .record_member_build(
            &member_of(&alice),
            session.clone(),
            vec!["search".to_string()],
        )
        .await;
    let first = runtime
        .tool_record_of_session(&alice, &session)
        .ok_or("the report of the member's build is remembered")?;
    assert_eq!(first.tools, ["search".to_string()]);

    // The member is built again on the session it keeps. Until that build
    // is reported, the record of the build before is no answer.
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "the record was written before the member's latest build was prepared"
    );
    assert_eq!(
        runtime.last_built_tools(&alice).await?,
        Some(first.clone()),
        "the store keeps the record of the build before"
    );

    preparer
        .record_member_build(
            &member_of(&alice),
            session.clone(),
            vec!["search".to_string(), "lookup".to_string()],
        )
        .await;
    let second = runtime
        .tool_record_of_session(&alice, &session)
        .ok_or("the report of the later build is remembered")?;
    assert_eq!(second.tools, ["lookup".to_string(), "search".to_string()]);
    assert_eq!(second.record_revision, first.record_revision + 1);
    Ok(())
}

/// A runtime over `core` with a customizer, a preparer that publishes tools
/// bound to it, and `alice`'s member live on a session, built held: the
/// preparer answered its build `HoldUntilReleased` before the composition,
/// and Core staged the hold. The composition has not run.
async fn held_before_the_composition(
    core: &Arc<HoldingCore>,
    alice: &AgentIdentity,
) -> Result<
    (
        Arc<IdentityRuntime>,
        Arc<CustomizerToolRegistry>,
        Arc<IdentityBuildPreparer>,
        SessionId,
    ),
    Box<dyn std::error::Error>,
> {
    let session = SessionId::new();
    bind_live(
        &core.core,
        alice,
        &meerkat_mob::ProfileName::from("personal"),
        1,
        Some(session.clone()),
    )?;
    let (runtime, registry) =
        runtime_with(core, Some(Arc::new(CountingCustomizer::default()))).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    let prepared = preparer
        .prepare_identity_member(
            &member_of(alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::HoldUntilReleased));
    core.stage_hold(&member_of(alice));
    Ok((runtime, registry, preparer, session))
}

/// A tool record written before the member's customizer tools were published
/// does not list them, so it is no answer for that member in a run: the
/// publication drops what the runtime remembered. Here a warm of the held
/// member wrote its record before the composition published its tools. The
/// publication of a held member's tools writes the record anew before it
/// releases the hold; in this row that read of the member's live tools fails
/// (the preparer has no session service), so nothing is remembered once the
/// member may run, and the store keeps the earlier record.
#[tokio::test]
async fn a_record_written_before_the_members_tools_were_published_is_not_answered_for_a_member_in_a_run()
-> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, registry, _preparer, session) =
        held_before_the_composition(&core, &alice).await?;

    // What a warm of the held member writes: its tools as they are before
    // the customizer's are published.
    let before = runtime
        .write_built_tools(&alice, &session, vec!["search".to_string()])
        .await?;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        Some(before.clone()),
        "the record the runtime wrote is remembered"
    );

    // The composition publishes the member's tools and releases its hold.
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    runtime.compose_member_builds().await;
    assert_eq!(
        registry.ensure(&alice).generation(),
        1,
        "the composition published the member's tools"
    );
    assert_eq!(core.released(), vec![member_of(&alice).to_string()]);
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "the record was written before the member's tools were published"
    );
    assert_eq!(
        runtime.last_built_tools(&alice).await?,
        Some(before),
        "the read before the release failed, so the store keeps the earlier record"
    );
    Ok(())
}

/// The report of a build that was held for unpublished tools is written to
/// the member's tool record and never remembered: Core read the member's
/// tools for it at a time the runtime does not know, which may be before
/// they were published. Here the report arrives after the composition
/// published the member's tools and released its hold.
#[tokio::test]
async fn the_report_of_a_build_held_for_unpublished_tools_is_not_answered_for_a_member_in_a_run()
-> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry, preparer, session) =
        held_before_the_composition(&core, &alice).await?;
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    runtime.compose_member_builds().await;
    assert_eq!(core.released(), vec![member_of(&alice).to_string()]);

    preparer
        .record_member_build(
            &member_of(&alice),
            session.clone(),
            vec!["search".to_string()],
        )
        .await;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "the report's tools may have been read before the member's tools were published"
    );
    let stored = runtime
        .last_built_tools(&alice)
        .await?
        .ok_or("the report is written to the member's tool record")?;
    assert_eq!(stored.tools, ["search".to_string()]);
    assert_eq!(
        core.released().len(),
        1,
        "the late report releases nothing again"
    );
    Ok(())
}

/// A record is remembered only when nothing was dropped for the identity
/// since its tools were read. A warm reads the member's tools, the member is
/// built again before the warm writes what it read, and the record lands
/// after the drop: it is written to the store, and it is no answer for the
/// member in a run. Tools read after the drop are remembered.
#[tokio::test]
async fn a_record_of_tools_read_before_a_drop_is_written_and_not_remembered() -> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    let preparer = IdentityBuildPreparer::new(false);
    preparer.bind(&runtime, None).await;
    let session = SessionId::new();

    let read_before = runtime.tools_read_mark(&alice);
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    let late = runtime
        .write_tools_read_at(&alice, &session, vec!["search".to_string()], read_before)
        .await?;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "the tools were read before the member was built again"
    );
    assert_eq!(
        runtime.last_built_tools(&alice).await?,
        Some(late),
        "the record is written all the same"
    );

    let read_after = runtime.tools_read_mark(&alice);
    let current = runtime
        .write_tools_read_at(
            &alice,
            &session,
            vec!["search".to_string(), "lookup".to_string()],
            read_after,
        )
        .await?;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        Some(current),
        "tools read after the drop are remembered"
    );
    Ok(())
}

/// A report that may be an earlier build's is written and not remembered.
/// Core reads a built member's tools before it reports them, and the report
/// of a build can still be on its way when the member is built again. So
/// when a build is prepared while an earlier build of the member is
/// unreported, the reports that follow may list what the member offered
/// before: none of them is remembered until a build of the member is
/// prepared with no report outstanding.
#[tokio::test]
async fn a_report_that_may_be_an_earlier_builds_is_written_and_not_remembered() -> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    let preparer = IdentityBuildPreparer::new(false);
    preparer.bind(&runtime, None).await;
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    let session = SessionId::new();
    let member = member_of(&alice);
    let prepare = || {
        preparer.prepare_identity_member(
            &member,
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::CommandDriven),
        )
    };
    let report = |tools: &[&str]| {
        preparer.record_member_build(
            &member,
            session.clone(),
            tools.iter().map(ToString::to_string).collect(),
        )
    };

    // A build of the member is prepared, and the member is built again
    // before Core reports that build.
    assert_eq!(prepare().await, Ok(MemberBuildPrepared::Prepared));
    assert_eq!(prepare().await, Ok(MemberBuildPrepared::Prepared));

    // Two reports arrive. Either may be the earlier build's.
    report(&["search"]).await;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "the first report may be the earlier build's"
    );
    report(&["search", "lookup"]).await;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "no build of the member was prepared since: the second report is not placed either"
    );
    let stored = runtime
        .last_built_tools(&alice)
        .await?
        .ok_or("both reports are written to the member's tool record")?;
    assert_eq!(stored.tools, ["lookup".to_string(), "search".to_string()]);

    // The next build is prepared with no report outstanding: its report is
    // the member's.
    assert_eq!(prepare().await, Ok(MemberBuildPrepared::Prepared));
    report(&["search"]).await;
    let placed = runtime
        .tool_record_of_session(&alice, &session)
        .ok_or("the report of a build prepared with none outstanding is remembered")?;
    assert_eq!(placed.tools, ["search".to_string()]);
    Ok(())
}

/// A refused preparation is followed by no build, so no report of it is
/// awaited: the next build's report is the member's.
#[tokio::test]
async fn a_refused_preparation_leaves_no_report_outstanding() -> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    let session = SessionId::new();

    let refused = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            std::future::ready(Err(meerkat_mob::MobError::Internal(
                "the identity's management did not read".to_string(),
            ))),
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(MemberBuildPreparationRefusal::Retryable { .. })
        ),
        "{refused:?}"
    );

    // The preparation is asked again and goes through; a host adopted the
    // identity, so its build is not held.
    let prepared = preparer
        .prepare_identity_member(
            &member_of(&alice),
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::IntentManaged),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));
    preparer
        .record_member_build(
            &member_of(&alice),
            session.clone(),
            vec!["search".to_string()],
        )
        .await;
    assert!(
        runtime.tool_record_of_session(&alice, &session).is_some(),
        "the refused preparation left no report outstanding"
    );
    Ok(())
}

/// A refused preparation does not erase the fact that a report of an earlier
/// build is still outstanding. Build A is prepared and its report is on its
/// way; preparation B meets it and is refused; preparation C, the retry,
/// goes through. A's report then arrives: it lists what the member offered
/// before it was built again, so it is written and not remembered.
#[tokio::test]
async fn a_report_outstanding_at_a_refused_preparation_is_not_remembered_after_the_retry()
-> TestResult {
    let alice = identity("personal:alice");
    let core = Arc::new(HoldingCore::default());
    let (runtime, _registry) = runtime_with(&core, None).await?;
    let preparer = IdentityBuildPreparer::new(true);
    preparer.bind(&runtime, None).await;
    let session = SessionId::new();
    let member = member_of(&alice);

    // Build A: a host adopted the identity, so its build is not held.
    let prepared = preparer
        .prepare_identity_member(
            &member,
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::IntentManaged),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));

    // Preparation B meets A's unreported build and is refused.
    let refused = preparer
        .prepare_identity_member(
            &member,
            alice.clone(),
            Some(Arc::clone(&runtime)),
            std::future::ready(Err(meerkat_mob::MobError::Internal(
                "the identity's management did not read".to_string(),
            ))),
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(MemberBuildPreparationRefusal::Retryable { .. })
        ),
        "{refused:?}"
    );

    // Preparation C, the retry, goes through.
    let prepared = preparer
        .prepare_identity_member(
            &member,
            alice.clone(),
            Some(Arc::clone(&runtime)),
            management(MemberIdentityManagement::IntentManaged),
        )
        .await;
    assert_eq!(prepared, Ok(MemberBuildPrepared::Prepared));

    // A's report arrives.
    preparer
        .record_member_build(&member, session.clone(), vec!["search".to_string()])
        .await;
    assert_eq!(
        runtime.tool_record_of_session(&alice, &session),
        None,
        "the report may be the earlier build's: the refusal did not make it placed"
    );
    let stored = runtime
        .last_built_tools(&alice)
        .await?
        .ok_or("the report is written to the member's tool record")?;
    assert_eq!(stored.tools, ["search".to_string()]);
    Ok(())
}
