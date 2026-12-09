//! The current role's discovery choice reaches the actual local operator
//! handed to a session build, even when the member's own profile disagrees.

use super::*;

const MEMBER: &str = "catalogue-worker";
const STEP: Duration = Duration::from_secs(60);

#[derive(Debug)]
struct OperatorHandover {
    choice: meerkat_core::ToolDiscovery,
    exact: Option<bool>,
    control_plane: Option<bool>,
    tools: Vec<Arc<meerkat_core::ToolDef>>,
    catalog: Vec<Arc<meerkat_core::ToolDef>>,
}

type Handovers = Arc<std::sync::Mutex<Vec<OperatorHandover>>>;

fn record_handovers(service: &MockSessionService) -> Handovers {
    let observed = Handovers::default();
    let captured = observed.clone();
    service.set_member_build_hook(Arc::new(move |request| {
        let Some(build) = request.build.as_ref() else {
            return;
        };
        if build
            .mob_member_binding
            .as_ref()
            .is_none_or(|binding| binding.member != MEMBER)
        {
            return;
        }
        let dispatcher = build.external_tools.as_ref();
        captured
            .lock()
            .expect("recorded handovers")
            .push(OperatorHandover {
                choice: build.tool_discovery.clone(),
                exact: dispatcher.map(|tools| tools.tool_catalog_capabilities().exact_catalog),
                control_plane: dispatcher.map(|tools| {
                    tools
                        .tool_catalog_capabilities()
                        .may_require_catalog_control_plane
                }),
                tools: dispatcher
                    .map(|tools| tools.tools().to_vec())
                    .unwrap_or_default(),
                catalog: dispatcher
                    .map(|tools| {
                        tools
                            .tool_catalog()
                            .iter()
                            .map(|entry| entry.tool.clone())
                            .collect()
                    })
                    .unwrap_or_default(),
            });
    }));
    observed
}

fn discovery(deferred: bool) -> crate::profile::ToolDiscoveryConfig {
    let mut choice = crate::profile::ToolDiscoveryConfig::default();
    if deferred {
        choice.mode = Some(meerkat_core::ToolDiscoveryMode::Deferred);
        choice.inline.push("role_pinned_tool".to_string());
    }
    choice
}

fn definition_and_recorded_profile(label: &str, deferred: bool) -> (MobDefinition, Profile) {
    let mut definition = with_unique_mob_id(sample_definition_with_mob_tools(), label);
    let role = definition
        .profiles
        .get_mut(&ProfileName::from("worker"))
        .and_then(ProfileBinding::as_inline_mut)
        .expect("inline role");
    role.runtime_mode = crate::MobRuntimeMode::TurnDriven;
    role.tools.discovery = discovery(deferred);
    let mut recorded = role.clone();
    recorded.tools.discovery = discovery(!deferred);
    (definition, recorded)
}

fn member_spec(recorded: Profile) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new("worker", MEMBER);
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec.override_profile = Some(recorded);
    spec
}

fn assert_last_handover(observed: &Handovers, count: usize, deferred: bool, path: &str) {
    let observations = observed.lock().expect("recorded handovers");
    assert_eq!(
        observations.len(),
        count,
        "{path}: one handover per actual build"
    );
    let actual = observations.last().expect("an actual member build");
    assert_eq!(
        actual.choice,
        discovery(deferred).to_build(),
        "{path}: full current-role choice reaches the build"
    );
    assert!(
        actual.tools.iter().any(|tool| tool.name == "list_members"),
        "{path}: the actual local operator is present"
    );
    assert_eq!(
        serde_json::to_vec(&actual.tools).expect("tools JSON"),
        serde_json::to_vec(&actual.catalog).expect("catalog JSON"),
        "{path}: ordered tools and catalogue definitions agree"
    );
    assert_eq!(
        actual.exact,
        Some(deferred),
        "{path}: the local operator follows the current role, not the member's recorded profile"
    );
    assert_eq!(
        actual.control_plane,
        Some(false),
        "{path}: native operator tools request no discovery controls"
    );
    assert_eq!(
        serde_json::to_vec(&observations[0].tools).expect("first tools JSON"),
        serde_json::to_vec(&actual.tools).expect("last tools JSON"),
        "{path}: rebuilding preserves all ordered operator definitions"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_spawn_hands_the_current_role_choice_to_its_local_operator() {
    for deferred in [true, false] {
        let (definition, recorded) =
            definition_and_recorded_profile("operator-spawn-role", deferred);
        let service = Arc::new(MockSessionService::new());
        let _ = service.enable_runtime_adapter();
        let observed = record_handovers(&service);
        let handle = MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create mob");
        handle
            .spawn_spec(member_spec(recorded))
            .await
            .expect("spawn member");
        assert_last_handover(&observed, 1, deferred, "fresh spawn");
        crash_stop_and_release_routes(handle).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_warm_revival_hands_the_current_role_choice_to_its_local_operator() {
    for deferred in [true, false] {
        let (definition, recorded) =
            definition_and_recorded_profile("operator-revival-role", deferred);
        let service = Arc::new(MockSessionService::new());
        let _ = service.enable_runtime_adapter();
        let observed = record_handovers(&service);
        let handle = MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create mob");
        handle
            .spawn_spec(member_spec(recorded))
            .await
            .expect("spawn member");
        let member = AgentIdentity::from(MEMBER);
        let session = handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("member session");
        MobSessionService::discard_live_session(service.as_ref(), &session)
            .await
            .expect("discard live actor");
        tokio::time::timeout(
            STEP,
            handle
                .member(&member)
                .await
                .expect("member handle")
                .internal_turn(ContentInput::from("wake the member")),
        )
        .await
        .expect("revival answers")
        .expect("revive member");
        assert_eq!(
            last_member_build(&service, &member).await.resume_session_id,
            Some(session),
            "warm revival rebuilds the existing session"
        );
        assert_last_handover(&observed, 2, deferred, "warm revival");
        crash_stop_and_release_routes(handle).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_resume_hands_the_current_role_choice_to_its_local_operator() {
    for deferred in [true, false] {
        let (definition, recorded) =
            definition_and_recorded_profile("operator-explicit-role", deferred);
        let service = Arc::new(MockSessionService::new());
        let _ = service.enable_runtime_adapter();
        let observed = record_handovers(&service);
        let handle = MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create mob");
        handle
            .spawn_spec(member_spec(recorded))
            .await
            .expect("spawn member");
        let member = AgentIdentity::from(MEMBER);
        let session = handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("member session");
        handle.stop().await.expect("stop mob");
        MobSessionService::discard_live_session(service.as_ref(), &session)
            .await
            .expect("discard live actor");
        tokio::time::timeout(STEP, handle.resume())
            .await
            .expect("resume answers")
            .expect("explicit resume");
        assert_eq!(
            last_member_build(&service, &member).await.resume_session_id,
            Some(session),
            "explicit resume rebuilds the existing session"
        );
        assert_last_handover(&observed, 2, deferred, "explicit resume");
        crash_stop_and_release_routes(handle).await;
    }
}

/// A store-owned entry whose member is no longer seated is attached to a
/// separately prepared cold session. Its created custody makes the row's tooling
/// part of preparation (`StoreOwnedResume`); an ordinary Resume launch
/// without that custody would use the already-resolved mount path instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_owned_session_mount_hands_the_current_role_choice_to_its_local_operator() {
    use crate::identity::{CreatedIdentitySpec, IdentityPolicyOutcome};
    use crate::runtime::{
        CreatedIdentityRequest, IdentityChangeConsentInput, IdentityChangeOutcome,
        IdentityChangeRequesterInput, IdentityEntryOrigin, IdentityEntryRead, IdentityOperation,
        StoreOwnedIdentityCreate,
    };

    for deferred in [true, false] {
        let (definition, recorded) =
            definition_and_recorded_profile("operator-session-mount-role", deferred);
        let keys = tempfile::tempdir().expect("comms identity root");
        let storage = MobStorage::in_memory();
        assert!(
            storage.identity_member.is_some(),
            "use the paired row store"
        );
        let service = Arc::new(MockSessionService::new());
        let _ = service.enable_runtime_adapter();
        let observed = record_handovers(&service);
        let handle = MobBuilder::new(definition, storage)
            .with_session_service(service.clone())
            .with_member_comms_identity_root(keys.path())
            .create()
            .await
            .expect("create mob");
        let digest = meerkat_core::approval::decision::Sha256Digest::of(b"create-catalogue-worker");
        let created = handle
            .create_store_owned_identities(
                StoreOwnedIdentityCreate::new(
                    IdentityOperation::new("create-catalogue-worker", digest.as_str()),
                    IdentityChangeRequesterInput::host("catalogue-test"),
                    vec![CreatedIdentityRequest::new(CreatedIdentitySpec::new(
                        MEMBER, "worker",
                    ))],
                ),
                IdentityChangeConsentInput::Policy(IdentityPolicyOutcome::Allow),
            )
            .await
            .expect("create the store-owned entry");
        assert!(matches!(
            created.change,
            IdentityChangeOutcome::Committed { .. }
        ));
        let member = AgentIdentity::from(MEMBER);
        tokio::time::timeout(STEP, handle.ensure_member_live(&member))
            .await
            .expect("first wake answers")
            .expect("materialize member");
        let retired_session = handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("member session");
        handle
            .retire(member.clone())
            .await
            .expect("retire member while retaining its entry");
        assert!(
            handle
                .get_member(&member)
                .await
                .expect("read roster")
                .is_none()
        );
        assert!(
            matches!(handle.identity_entry(&member).expect("entry read"),
            IdentityEntryRead::Entry(view) if view.origin == IdentityEntryOrigin::Created)
        );
        // The mock cannot revive its own archived sessions. Prepare a distinct,
        // still-loadable cold document, as standalone_resume_session_for_test
        // does, without changing either archive or runtime-destroyed flags.
        let created = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: "claude-sonnet-4-5".to_string(),
                prompt: "adopted session".into(),
                system_prompt: meerkat_core::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                build: Some(meerkat_core::service::SessionBuildOptions {
                    comms_name: Some(
                        super::super::actor::render_member_comms_name(
                            handle.definition().id.as_str(),
                            "worker",
                            MEMBER,
                        )
                        .expect("member comms name"),
                    ),
                    mob_member_binding: None,
                    ..Default::default()
                }),
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                labels: None,
            })
            .await
            .expect("prepare a loadable session to attach");
        let session = created.session_id;
        assert_ne!(
            session, retired_session,
            "the mock's archived session stays archived"
        );
        MobSessionService::discard_live_session(service.as_ref(), &session)
            .await
            .expect("leave the prepared session cold");
        service.session_comms_names.write().await.remove(&session);
        let committed = service
            .load_persisted_session(&session)
            .await
            .expect("read the committed cold session")
            .expect("the cold session is loadable");
        assert!(
            matches!(
                meerkat_core::InheritedVisibilityEvidence::from_committed_session(&committed)
                    .expect("the actual minted document carries visibility evidence"),
                meerkat_core::InheritedVisibilityEvidence::Unrestricted
            ),
            "the session-backed mount resolves positive unrestricted evidence"
        );
        let mut spec = SpawnMemberSpec::host_root("worker", member.clone())
            .with_created_custody(true)
            .with_launch_mode(crate::launch::MemberLaunchMode::Resume {
                bridge_session_id: session.clone(),
                resume_from_role: None,
            });
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        spec.override_profile = Some(recorded);
        tokio::time::timeout(STEP, handle.spawn_spec(spec))
            .await
            .expect("reattachment answers")
            .expect("reattach store-owned member");
        assert_eq!(
            last_member_build(&service, &member).await.resume_session_id,
            Some(session),
            "session mount rebuilds the persisted session"
        );
        assert_last_handover(&observed, 2, deferred, "store-owned session mount");
        crash_stop_and_release_routes(handle).await;
    }
}
