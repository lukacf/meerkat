//! Rows for the refusal to place a member whose profile gives the mob tools:
//! a placed spawn through a stock composition's mob, for a profile the
//! definition writes, for a spawn's own profile, for a realm profile a role
//! names, and in a mob an agent created.
//!
//! Core asks a spawn customizer's `check_placed_profile` on a placed respawn
//! before it retires anything, and on the revival of a placed member, as it
//! asks on a placed spawn: its own rows hold that (`placed_member_respawn`,
//! `host_member_revival`). These rows hold what the guard answers when it is
//! asked.

#![allow(clippy::expect_used)]

use std::sync::Arc;

use super::PlacedMemberRefusal;

/// A stock composition of `definition` over `storage`, with the agent mob
/// tools installed as both gateways install them; kept alive with its
/// working directory.
struct Hosted {
    runtime: crate::MobRuntime,
    _dir: tempfile::TempDir,
}

async fn hosted(
    definition: meerkat_mob::MobDefinition,
    storage: meerkat_mob::MobStorage,
) -> Hosted {
    let dir = tempfile::tempdir().expect("dir");
    let store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blobs: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(crate::blob_store::Base64BlobStoreAdapter::new(Arc::new(
            crate::blob_store::ObjectStoreBlobStore::memory(),
        )));
    let machine = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(store.clone(), blobs.clone())
            .expect("runtime machine"),
    );
    let jobs: Arc<dyn meerkat::DetachedJobStore> = Arc::new(meerkat::MemoryDetachedJobStore::new());
    let mut builder = meerkat::FactoryAgentBuilder::new(
        meerkat::AgentFactory::new(dir.path())
            .builtins(false)
            .comms(true),
        meerkat::Config::default(),
    );
    builder.default_detached_job_store = Some(Arc::clone(&jobs));
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        builder,
        4,
        Arc::new(meerkat_store::MemoryStore::new()),
        store.clone(),
        blobs,
    ));
    let spec = crate::MobBootstrapSpec::new(definition, storage, service)
        .with_session_runtime_adapter(machine)
        .expect("adopt the runtime owner")
        .with_runtime_delivery(crate::MobRuntimeDelivery::new(store, jobs))
        .with_agent_mob_tools(Arc::new(std::sync::RwLock::new(None)))
        .expect("install the agent mob tools");
    let runtime = Box::pin(crate::MobRuntime::bootstrap(spec))
        .await
        .expect("bootstrap");
    Hosted { runtime, _dir: dir }
}

/// A spawn of `profile` as `member`, placed on another host.
fn placed(profile: &str, member: &str) -> meerkat_mob::SpawnMemberSpec {
    let mut spec = meerkat_mob::SpawnMemberSpec::new(profile, member);
    spec.placement = Some(meerkat_mob::machines::mob_machine::HostId::from(
        "12D3KooWRemoteHost",
    ));
    spec
}

/// The refusal a placed spawn that asked for `profile` gets.
fn mob_tools_refusal(profile: &str) -> PlacedMemberRefusal {
    PlacedMemberRefusal::MobTools {
        profile: meerkat_mob::ProfileName::from(profile),
    }
}

/// Whether a placed spawn that asked for `profile` ended with that refusal:
/// it stopped at the check of the profile it resolved, before Core compiled
/// the member's portable spec or opened its host ladder, so nothing reached
/// the other host. Past that check this placement ends otherwise: the host
/// it names is not bound.
fn is_mob_tools_refusal(
    result: &Result<meerkat_mob::SpawnResult, meerkat_mob::MobError>,
    profile: &str,
) -> bool {
    matches!(
        result,
        Err(meerkat_mob::MobError::WiringError(message))
            if *message == mob_tools_refusal(profile).to_string()
    )
}

/// Assert `result` is that refusal: its kind, and a text that starts with
/// the kind and names the profile the spawn asked for.
fn assert_mob_tools_refusal(
    result: &Result<meerkat_mob::SpawnResult, meerkat_mob::MobError>,
    profile: &str,
    what: &str,
) {
    let expected = mob_tools_refusal(profile);
    assert_eq!(expected.kind(), "placed_member_mob_tools_unsupported");
    let text = expected.to_string();
    assert!(
        text.starts_with("placed_member_mob_tools_unsupported: "),
        "{text}"
    );
    assert!(text.contains(&format!("'{profile}'")), "{text}");
    assert!(
        is_mob_tools_refusal(result, profile),
        "{what}: expected `{expected}`, got {result:?}"
    );
}

/// The members a mob holds.
async fn members(handle: &meerkat_mob::MobHandle) -> Vec<String> {
    handle
        .list_members()
        .await
        .into_iter()
        .map(|entry| entry.agent_identity.to_string())
        .collect()
}

/// The inline profile `name` of `definition`.
fn inline_profile(definition: &meerkat_mob::MobDefinition, name: &str) -> meerkat_mob::Profile {
    definition
        .profiles
        .get(&meerkat_mob::ProfileName::from(name))
        .and_then(meerkat_mob::ProfileBinding::as_inline)
        .expect("an inline profile")
        .clone()
}

/// A member placed on another host is built there with the mob's operator
/// tools where its profile gives the mob tools, and nothing of this host
/// bounds them: a placed spawn whose definition profile, or whose own
/// override profile, sets `tools.mob` is refused before anything is compiled
/// or sent. A placed spawn whose profile does not set it is not refused for
/// it.
#[tokio::test]
async fn a_placed_spawn_whose_profile_gives_the_mob_tools_is_refused() {
    let definition = meerkat_mob::MobDefinition::from_toml(
        r#"
[mob]
id = "placed-operator-inline"

[profiles.operator]
model = "gpt-5.5"

[profiles.operator.tools]
mob = true

[profiles.plain]
model = "gpt-5.5"
"#,
    )
    .expect("definition");
    let plain = inline_profile(&definition, "plain");
    assert!(!plain.tools.mob, "the plain profile gives no mob tools");
    let hosted = hosted(definition, meerkat_mob::MobStorage::in_memory()).await;
    let handle = hosted.runtime.handle();

    assert_mob_tools_refusal(
        &handle.spawn_spec(placed("operator", "member-1")).await,
        "operator",
        "the definition's profile",
    );

    let mut overridden = placed("plain", "member-2");
    let mut profile = plain;
    profile.tools.mob = true;
    overridden.override_profile = Some(profile);
    assert_mob_tools_refusal(
        &handle.spawn_spec(overridden).await,
        "plain",
        "the spawn's own profile",
    );

    let unrelated = handle.spawn_spec(placed("plain", "member-3")).await;
    assert!(
        !is_mob_tools_refusal(&unrelated, "plain"),
        "no mob tools: {unrelated:?}"
    );
    assert!(
        unrelated.is_err(),
        "the host this placement names is not bound: {unrelated:?}"
    );
    assert!(members(&handle).await.is_empty());
    let _ = handle.shutdown().await;
}

/// A realm profile's tool choices ride a placed member's portable spec as
/// the definition's do: a placed spawn of a role whose realm profile sets
/// `tools.mob` is refused before anything is compiled or sent, and the
/// refusal names the role the spawn asked for.
#[tokio::test]
async fn a_placed_spawn_of_a_role_whose_realm_profile_gives_the_mob_tools_is_refused() {
    use meerkat_mob::store::RealmProfileStore as _;

    let definition = meerkat_mob::MobDefinition::from_toml(
        r#"
[mob]
id = "placed-operator-realm"

[profiles.plain]
model = "gpt-5.5"

[profiles.shared]
realm_profile = "org-operator"

[profiles.quiet]
realm_profile = "org-plain"
"#,
    )
    .expect("definition");
    let plain = inline_profile(&definition, "plain");
    let mut operator = plain.clone();
    operator.tools.mob = true;
    let realm = Arc::new(meerkat_mob::store::InMemoryRealmProfileStore::new());
    realm
        .create("org-operator", &operator)
        .await
        .expect("the realm profile with the mob tools");
    realm
        .create("org-plain", &plain)
        .await
        .expect("the realm profile without them");
    let storage = meerkat_mob::MobStorage::in_memory().with_realm_profile_store(Some(realm));
    let hosted = hosted(definition, storage).await;
    let handle = hosted.runtime.handle();

    assert_mob_tools_refusal(
        &handle.spawn_spec(placed("shared", "member-1")).await,
        "shared",
        "the realm profile",
    );

    let unrelated = handle.spawn_spec(placed("quiet", "member-2")).await;
    assert!(
        !is_mob_tools_refusal(&unrelated, "quiet"),
        "a realm profile without the mob tools: {unrelated:?}"
    );
    assert!(members(&handle).await.is_empty());
    let _ = handle.shutdown().await;
}

/// An agent's child mob declares its own profiles (the agent mob tools create
/// it as an agent's `mob_create` does): a placed spawn there whose profile
/// sets `tools.mob` is refused as in the launch's own mob.
#[tokio::test]
async fn an_agent_created_child_mob_refuses_a_placed_spawn_with_the_mob_tools() {
    let root = meerkat_mob::MobDefinition::from_toml(
        "[mob]\nid = \"placed-operator-root\"\n\n[profiles.plain]\nmodel = \"gpt-5.5\"\n",
    )
    .expect("root definition");
    let hosted = hosted(root, meerkat_mob::MobStorage::in_memory()).await;
    let state = hosted
        .runtime
        .agent_mob_mcp_state()
        .expect("the agent mob tools");

    let child_definition = meerkat_mob::MobDefinition::from_toml(
        r#"
[mob]
id = "placed-operator-child"

[profiles.operator]
model = "gpt-5.5"

[profiles.operator.tools]
mob = true

[profiles.plain]
model = "gpt-5.5"
"#,
    )
    .expect("child definition");
    let child_id = state
        .mob_create_definition_with_owner_bridge_session(
            child_definition,
            meerkat_core::SessionId::new(),
            true,
            false,
        )
        .await
        .expect("create the child mob");
    let child = state.handle_for(&child_id).await.expect("the child mob");

    assert_mob_tools_refusal(
        &child.spawn_spec(placed("operator", "member-1")).await,
        "operator",
        "the child mob's profile",
    );
    let unrelated = child.spawn_spec(placed("plain", "member-2")).await;
    assert!(
        !is_mob_tools_refusal(&unrelated, "plain"),
        "no mob tools: {unrelated:?}"
    );
    assert!(members(&child).await.is_empty());
    let _ = hosted.runtime.handle().shutdown().await;
}
