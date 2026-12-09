//! A profile's `tools.discovery` sub-table on its way to a member's builds:
//! declared in TOML as a host declares it, kept in the mob's store, read back
//! by a later runtime, and carried by the member's first build and by its
//! rebuild at a revival.

use super::*;

const MEMBER: &str = "desk-north";
const PINNED: &str = "orders_lookup";

/// A one-profile definition declared in TOML, in a mob of its own, whose
/// `worker` profile states `discovery`: the lines of its
/// `[profiles.worker.tools.discovery]` table, or none when empty.
fn declared(label: &str, discovery: &str) -> MobDefinition {
    let table = if discovery.is_empty() {
        String::new()
    } else {
        format!("\n[profiles.worker.tools.discovery]\n{discovery}\n")
    };
    let toml = format!(
        "[mob]\nid = \"declared\"\n\n[profiles.worker]\nmodel = \"claude-sonnet-4-5\"\n\n\
         [profiles.worker.tools]\ncomms = true\n{table}"
    );
    with_unique_mob_id(
        MobDefinition::from_toml(&toml).expect("the declared definition parses"),
        label,
    )
}

/// What `mode = "deferred"` with [`PINNED`] pinned is to a build.
fn deferred_with_the_pin() -> meerkat_core::ToolDiscovery {
    let mut expected =
        meerkat_core::ToolDiscovery::with_mode(Some(meerkat_core::ToolDiscoveryMode::Deferred));
    expected.inline.insert(PINNED);
    expected
}

fn worker_discovery(definition: &MobDefinition) -> crate::profile::ToolDiscoveryConfig {
    definition.profiles[&ProfileName::from("worker")]
        .as_inline()
        .expect("an inline profile")
        .tools
        .discovery
        .clone()
}

fn worker_spec(member: &AgentIdentity) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec
}

/// The path a host's definition takes: declared in TOML with a discovery
/// choice, written to the mob's store, and read back by a later runtime
/// that is given the store and no definition. The definition that runtime
/// runs states the choice, and the build of a member it spawns carries the
/// mode and the pinned name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declared_discovery_choice_is_read_back_from_the_store_and_reaches_a_members_build() {
    let definition = declared(
        "discovery-stored",
        &format!("mode = \"deferred\"\ninline = [\"{PINNED}\"]"),
    );
    let declared_choice = worker_discovery(&definition);
    assert_eq!(declared_choice.to_build(), deferred_with_the_pin());

    let directory = tempfile::tempdir().expect("temporary mob directory");
    let database = directory.path().join("mob.db");
    let first_service = Arc::new(MockSessionService::new());
    let _ = first_service.enable_runtime_adapter();
    let created = MobBuilder::new(
        definition,
        MobStorage::persistent(&database).expect("open persistent mob storage"),
    )
    .with_session_service(first_service)
    .allow_ephemeral_sessions(true)
    .create()
    .await
    .expect("create the mob");
    created.shutdown().await.expect("stop the first runtime");
    drop(created);

    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let resumed = MobBuilder::for_resume(
        MobStorage::persistent(&database).expect("reopen persistent mob storage"),
    )
    .with_session_service(service.clone())
    .allow_ephemeral_sessions(true)
    .resume()
    .await
    .expect("resume the mob from its store");
    assert_eq!(
        worker_discovery(resumed.definition()),
        declared_choice,
        "the definition read back from the store states the choice"
    );

    let member = AgentIdentity::from(MEMBER);
    resumed
        .spawn_spec(worker_spec(&member))
        .await
        .expect("the member spawns");
    assert_eq!(
        last_member_build(&service, &member).await.tool_discovery,
        deferred_with_the_pin(),
        "the member's build carries the mode and the pinned name"
    );
    crash_stop_and_release_routes(resumed).await;
}

/// The member's first build and its rebuild at a revival both carry the
/// choice its profile states, and a member of a profile without the
/// sub-table is built and rebuilt with the default, which states nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_members_first_build_and_its_rebuild_carry_the_profiles_discovery_choice() {
    for (label, discovery, expected) in [
        (
            "discovery-revived",
            format!("mode = \"deferred\"\ninline = [\"{PINNED}\"]"),
            deferred_with_the_pin(),
        ),
        (
            "discovery-inline-revived",
            "mode = \"inline\"".to_string(),
            meerkat_core::ToolDiscovery::with_mode(Some(meerkat_core::ToolDiscoveryMode::Inline)),
        ),
        (
            "discovery-unstated",
            String::new(),
            meerkat_core::ToolDiscovery::default(),
        ),
    ] {
        let member = AgentIdentity::from(MEMBER);
        let service = Arc::new(MockSessionService::new());
        let _ = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let restart_storage = MobStorage::with_events_and_runtime_metadata(
            storage.events.clone(),
            storage.runtime_metadata.clone(),
        );
        let handle = MobBuilder::new(declared(label, &discovery), storage)
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create the mob");
        handle
            .spawn_spec(worker_spec(&member))
            .await
            .expect("the member spawns");
        let first = last_member_build(&service, &member).await;
        assert_eq!(first.tool_discovery, expected, "{label}: the first build");

        let session = handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("the member's session");
        MobSessionService::discard_live_session(service.as_ref(), &session)
            .await
            .expect("discard the live session");
        crash_stop_and_release_routes(handle).await;
        let resumed = MobBuilder::for_resume(restart_storage)
            .with_session_service(service.clone())
            .with_member_restore_policy(MemberRestorePolicy::Eager)
            .resume()
            .await
            .expect("resume the mob");
        let rebuilt = last_member_build(&service, &member).await;
        assert!(
            rebuilt.resume_session_id.is_some(),
            "{label}: the member is rebuilt on its session"
        );
        assert_eq!(rebuilt.tool_discovery, expected, "{label}: the rebuild");
        crash_stop_and_release_routes(resumed).await;
    }
}

/// A member whose spawn carried a profile of its own is built on that record
/// at every later build. Its discovery choice is its role's all the same, as
/// the role's table stands when the build runs: a choice the role gains while
/// the mob is down reaches the member at its rebuild, and a choice the role
/// drops leaves it.
async fn a_recorded_profile_follows_its_roles_table(label: &str, before: &str, after: &str) {
    let definition = declared(label, before);
    let mut changed = declared(label, after);
    changed.id = definition.id.clone();
    let member = AgentIdentity::from(MEMBER);
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let storage = MobStorage::in_memory();
    let restart_storage = MobStorage::with_events_and_runtime_metadata(
        storage.events.clone(),
        storage.runtime_metadata.clone(),
    );
    let handle = MobBuilder::new(definition.clone(), storage)
        .with_session_service(service.clone())
        .create()
        .await
        .expect("create the mob");
    // The spawn carries the role's profile as its own, so the member's
    // record holds a profile: the role's table as it stands now.
    let mut spec = worker_spec(&member);
    spec.override_profile = Some(
        definition.profiles[&ProfileName::from("worker")]
            .as_inline()
            .expect("an inline profile")
            .clone(),
    );
    handle.spawn_spec(spec).await.expect("the member spawns");
    let first = last_member_build(&service, &member).await;
    assert_eq!(
        first.tool_discovery,
        worker_discovery(&definition).to_build(),
        "{label}: the first build"
    );

    let session = handle
        .resolve_bridge_session_id(&member)
        .await
        .expect("the member's session");
    MobSessionService::discard_live_session(service.as_ref(), &session)
        .await
        .expect("discard the live session");
    crash_stop_and_release_routes(handle).await;
    restart_storage
        .update_definition(1, changed.clone())
        .await
        .expect("the role's table changes while the mob is down");
    let resumed = MobBuilder::for_resume(restart_storage)
        .with_session_service(service.clone())
        .with_member_restore_policy(MemberRestorePolicy::Eager)
        .resume()
        .await
        .expect("resume the mob");
    let rebuilt = last_member_build(&service, &member).await;
    assert!(
        rebuilt.resume_session_id.is_some(),
        "{label}: the member is rebuilt on its session"
    );
    assert_eq!(
        rebuilt.tool_discovery,
        worker_discovery(&changed).to_build(),
        "{label}: the rebuild follows the role's table as it stands"
    );
    crash_stop_and_release_routes(resumed).await;
}

/// The role gains a choice while the mob is down: the member, built on a
/// record that holds none, is rebuilt with the role's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_with_a_recorded_profile_gains_the_discovery_choice_its_role_gains() {
    a_recorded_profile_follows_its_roles_table(
        "discovery-role-gains",
        "",
        &format!("mode = \"deferred\"\ninline = [\"{PINNED}\"]"),
    )
    .await;
}

/// The role drops its choice while the mob is down: the member, built on a
/// record that holds the choice, is rebuilt with none. This is what makes
/// the key safe to switch off for a role.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_with_a_recorded_profile_loses_the_discovery_choice_its_role_drops() {
    a_recorded_profile_follows_its_roles_table(
        "discovery-role-drops",
        &format!("mode = \"deferred\"\ninline = [\"{PINNED}\"]"),
        "",
    )
    .await;
}

/// An identity adopted with its role's named profile. Its sealed material
/// holds the profile in the portable form, which carries no discovery
/// choice, and its member is built on that form: the build follows the
/// role's table all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_identitys_member_is_built_with_its_roles_discovery_choice() {
    let definition = declared(
        "discovery-adopted",
        &format!("mode = \"deferred\"\ninline = [\"{PINNED}\"]"),
    );
    let mob_id = definition.id.clone();
    let event_store = InMemoryMobEventStore::new();
    let identity_store = Arc::new(InMemoryMobIdentityStore::paired_with_event_store(
        &event_store,
        Arc::new(crate::store::SystemMobIdentityStoreClock),
    ));
    let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        PersistentMockBuilder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let storage = MobStorage {
        events: Arc::new(event_store),
        runs: Arc::new(InMemoryMobRunStore::new()),
        specs: Arc::new(InMemoryMobSpecStore::new()),
        definition_projection_composition:
            crate::storage::DefinitionProjectionComposition::Independent,
        runtime_metadata: Arc::new(InMemoryMobRuntimeMetadataStore::new()),
        identity: identity_store.clone(),
        identity_member: Some(identity_store.clone()),
        identity_status: Arc::new(InMemoryMobIdentityStatusStore::new()),
        identity_status_projection_order: Default::default(),
        realm_profiles: None,
        forked_participants: None,
    };
    let handle = MobBuilder::new(definition, storage)
        .with_session_service(service)
        .with_spawn_base_prompt_source(Arc::new(crate::StaticSpawnBasePromptSource(
            "adoption base prompt".to_string(),
        )))
        .create()
        .await
        .expect("create the mob");
    let member = AgentIdentity::from(MEMBER);
    handle
        .spawn_spec(worker_spec(&member))
        .await
        .expect("the member spawns");
    let session_id = handle
        .resolve_bridge_session_id(&member)
        .await
        .expect("the member's session");
    let session_target = || crate::identity::DesiredSessionTarget {
        session_id: session_id.clone(),
        lineage_id: meerkat_core::SessionLineageId::for_session(&session_id),
        lineage_generation: meerkat_core::SessionGeneration::INITIAL,
        authority_policy: crate::identity::DesiredSessionAuthorityPolicy::RequireExisting,
    };
    handle
        .adopt_member_identity_declaration(crate::identity::AdoptMemberIdentityDeclaration {
            mob_id: mob_id.clone(),
            agent_identity: member.clone(),
            request_id: crate::identity::IdentityAdoptionId::new("adopt-desk")
                .expect("valid adoption id"),
            precondition: crate::identity::IdentityAdoptionPrecondition::ExpectedAbsent,
            declaration_scope: crate::identity::IdentityDeclarationScopeId::new("desk-policy")
                .expect("valid declaration scope"),
            declaration_revision: 1,
            session: session_target(),
            member: crate::identity::IdentityProfileMemberDeclaration {
                profile_name: ProfileName::from("worker"),
                profile_override: None,
                model_override: None,
                external_addressable_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                system_prompt_override: None,
                tool_access_policy: None,
                auth_binding: None,
                budget_limits: None,
                runtime_mode: Some(meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven),
                required_env_keys: Vec::new(),
                required_local_callback_tools: Vec::new(),
                execution: crate::identity::DesiredExecution::ControllingSession,
            },
            wiring_custody: crate::identity::IdentityWiringCustody::ExternalManaged,
            owned_wiring: BTreeSet::new(),
            convergence: crate::identity::IdentityConvergenceMode::Drain { max_wait_ms: 5_000 },
        })
        .await
        .expect("adopt the member");

    let record = match identity_store
        .observe_identity_intent(&mob_id, &member)
        .await
        .expect("read the identity intent")
    {
        crate::identity::IdentityStoredObservation::Valid(record) => record,
        other => panic!("expected a valid identity intent, got {other:?}"),
    };
    let crate::identity::IdentityIntent::Present { member: sealed, .. } = &record.intent else {
        panic!("a present intent");
    };
    // What the identity's member is built on: its sealed portable profile,
    // lowered to a spawn as the identity reconciler lowers it.
    let spawn = crate::runtime::spec_compiler::spawn_spec_from_desired_member(
        &member,
        &session_target(),
        sealed,
    )
    .expect("the sealed member lowers to a spawn");
    let built_on = spawn
        .override_profile
        .as_ref()
        .expect("the spawn carries the sealed profile");
    assert!(
        built_on.tools.discovery.is_unset(),
        "the portable form carries no choice"
    );
    let config = crate::build::build_agent_config(crate::build::BuildAgentConfigParams {
        mob_id: &mob_id,
        profile_name: &ProfileName::from("worker"),
        agent_identity: &member,
        profile: built_on,
        definition: handle.definition(),
        realm_profile_store: None,
        external_tools: None,
        compaction_curator_override: None,
        context: None,
        labels: None,
        additional_instructions: None,
        shell_env: None,
        mob_tool_authority_context: None,
        mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
        tool_access_policy: None,
        inherited_tool_filter: None,
        system_prompt_override: None,
    })
    .await
    .expect("the member's build config");
    assert_eq!(
        config.tool_discovery,
        deferred_with_the_pin(),
        "the identity's member is built with its role's choice"
    );
}
