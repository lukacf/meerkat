//! Both builder restore arms hand the current role's discovery choice to
//! the real Operator dispatcher, even when the member's recorded profile
//! carries the opposite choice. The host hook only observes the build;
//! every assertion runs in the test after the lifecycle operation returns.

#![cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]

use super::*;

const MEMBER: &str = "operator-resume-worker";
const OPERATOR_TOOL: &str = "list_members";

#[derive(Clone, Copy, Debug)]
enum RestorePath {
    Durable,
    Fresh,
}

#[derive(Debug)]
struct OperatorSurface {
    names: Vec<String>,
    tool_definitions: Result<Vec<String>, String>,
    catalog_definitions: Result<Vec<String>, String>,
    exact_catalog: bool,
    may_require_catalog_control_plane: bool,
}

#[derive(Debug)]
struct ObservedBuild {
    member: Option<String>,
    discovery: meerkat_core::ToolDiscovery,
    session_build_intent: meerkat_core::SessionBuildIntent,
    carried_session_id: Option<SessionId>,
    effective_resume_session_id: Option<SessionId>,
    operator: Option<OperatorSurface>,
}

type ObservedBuilds = Arc<std::sync::Mutex<Vec<Option<ObservedBuild>>>>;

fn capture_member_builds(service: &MockSessionService) -> ObservedBuilds {
    let observations = Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = observations.clone();
    service.set_member_build_hook(Arc::new(move |request| {
        let observed = request.build.as_ref().map(|build| ObservedBuild {
            member: build
                .mob_member_binding
                .as_ref()
                .map(|binding| binding.member.clone()),
            discovery: build.tool_discovery.clone(),
            session_build_intent: build.session_build_intent(),
            carried_session_id: build
                .resume_session
                .as_ref()
                .map(|session| session.id().clone()),
            effective_resume_session_id: (build.session_build_intent()
                == meerkat_core::SessionBuildIntent::Resume)
                .then(|| {
                    build
                        .resume_session
                        .as_ref()
                        .map(|session| session.id().clone())
                })
                .flatten(),
            operator: build.external_tools.as_ref().map(|dispatcher| {
                let tools = dispatcher.tools();
                let catalog = dispatcher.tool_catalog();
                let capabilities = dispatcher.tool_catalog_capabilities();
                OperatorSurface {
                    names: tools.iter().map(|tool| tool.name.to_string()).collect(),
                    tool_definitions: tools
                        .iter()
                        .map(|tool| {
                            serde_json::to_string(tool.as_ref()).map_err(|error| error.to_string())
                        })
                        .collect(),
                    catalog_definitions: catalog
                        .iter()
                        .map(|entry| {
                            serde_json::to_string(entry.tool.as_ref())
                                .map_err(|error| error.to_string())
                        })
                        .collect(),
                    exact_catalog: capabilities.exact_catalog,
                    may_require_catalog_control_plane: capabilities
                        .may_require_catalog_control_plane,
                }
            }),
        });
        captured
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(observed);
    }));
    observations
}

fn take_one_build(observations: &ObservedBuilds, phase: &str) -> ObservedBuild {
    let mut builds = std::mem::take(
        &mut *observations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    assert_eq!(
        builds.len(),
        1,
        "{phase}: exactly one member build: {builds:?}"
    );
    builds
        .pop()
        .flatten()
        .expect("the observed member create carries build options")
}

fn expected_discovery(deferred: bool) -> meerkat_core::ToolDiscovery {
    if deferred {
        let mut discovery =
            meerkat_core::ToolDiscovery::with_mode(Some(meerkat_core::ToolDiscoveryMode::Deferred));
        discovery.inline.insert(OPERATOR_TOOL);
        discovery
    } else {
        meerkat_core::ToolDiscovery::default()
    }
}

fn definition(label: &str, deferred: bool) -> MobDefinition {
    let discovery = if deferred {
        format!(
            "\n[profiles.worker.tools.discovery]\nmode = \"deferred\"\ninline = [\"{OPERATOR_TOOL}\"]\n"
        )
    } else {
        String::new()
    };
    with_unique_mob_id(
        MobDefinition::from_toml(&format!(
            "[mob]\nid = \"operator-resume\"\n\n[profiles.worker]\n\
             model = \"claude-sonnet-4-5\"\n\n[profiles.worker.tools]\n\
             comms = true\nmob = true\n{discovery}"
        ))
        .expect("the role's declared profile parses"),
        label,
    )
}

fn assert_operator_handover(observed: &ObservedBuild, deferred: bool) {
    assert_eq!(observed.member.as_deref(), Some(MEMBER));
    assert_eq!(
        observed.discovery,
        expected_discovery(deferred),
        "the typed build carrier follows the current role, including its pinned name"
    );
    let operator = observed
        .operator
        .as_ref()
        .expect("tools.mob mounts the real Operator dispatcher");
    assert!(
        operator.names.iter().any(|name| name == OPERATOR_TOOL),
        "the build hands over a nonempty real Operator source: {operator:?}"
    );
    let definitions = operator
        .tool_definitions
        .as_ref()
        .expect("serialize actual tool definitions");
    let catalog = operator
        .catalog_definitions
        .as_ref()
        .expect("serialize actual catalog definitions");
    assert_eq!(
        definitions, catalog,
        "tools and catalog expose identical serialized definitions in the same order"
    );
    assert_eq!(
        operator.exact_catalog, deferred,
        "the actual Operator source follows the current role's opt-in"
    );
    assert!(!operator.may_require_catalog_control_plane);
}

async fn restore_follows_current_role(label: &str, path: RestorePath, after: bool) {
    let before = !after;
    let original_definition = definition(label, before);
    let mut current_definition = definition(label, after);
    current_definition.id = original_definition.id.clone();
    let recorded_profile = original_definition.profiles[&ProfileName::from("worker")]
        .as_inline()
        .expect("the role has an inline profile")
        .clone();
    assert_eq!(
        recorded_profile.tools.discovery.to_build(),
        expected_discovery(before)
    );

    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    if matches!(path, RestorePath::Fresh) {
        service.keep_no_durable_sessions();
    }
    let observations = capture_member_builds(&service);
    let storage = MobStorage::in_memory();
    let restart_storage = MobStorage::with_events_and_runtime_metadata(
        storage.events.clone(),
        storage.runtime_metadata.clone(),
    );
    let handle = MobBuilder::new(original_definition, storage)
        .with_session_service(service.clone())
        .allow_ephemeral_sessions(matches!(path, RestorePath::Fresh))
        .create()
        .await
        .expect("create the original mob");
    let member = AgentIdentity::from(MEMBER);
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec.override_profile = Some(recorded_profile);
    handle.spawn_spec(spec).await.expect("seat the member");
    let first = take_one_build(&observations, "initial spawn");
    assert_operator_handover(&first, before);
    assert_eq!(
        first.session_build_intent,
        meerkat_core::SessionBuildIntent::Mint,
        "the initial spawn mints a member under its pre-assigned session id"
    );
    assert_eq!(first.effective_resume_session_id, None);
    let entry = handle
        .get_member(&member)
        .await
        .expect("read the seated member")
        .expect("the member is seated");
    assert_eq!(
        entry
            .effective_profile_override
            .as_ref()
            .expect("the member records its own profile")
            .tools
            .discovery
            .to_build(),
        expected_discovery(before),
        "the stored member profile carries the choice the current role will replace"
    );
    let original_session = handle
        .resolve_bridge_session_id(&member)
        .await
        .expect("the original member session");
    // A raw carrier exists even for a mint. Its typed intent, not presence,
    // distinguishes a pre-assigned new session from an actual resume.
    assert_eq!(first.carried_session_id.as_ref(), Some(&original_session));
    let initial_record = last_member_build(&service, &member).await;
    assert_eq!(initial_record.session_id, original_session);
    assert_eq!(
        initial_record.session_build_intent,
        meerkat_core::SessionBuildIntent::Mint
    );
    assert_eq!(
        initial_record.resume_session_id.as_ref(),
        Some(&original_session)
    );
    MobSessionService::discard_live_session(service.as_ref(), &original_session)
        .await
        .expect("drop the live actor before the process restart");
    crash_stop_and_release_routes(handle).await;
    restart_storage
        .update_definition(1, current_definition)
        .await
        .expect("change only the role's discovery table while the mob is down");
    let resumed = MobBuilder::for_resume(restart_storage)
        .with_session_service(service.clone())
        .allow_ephemeral_sessions(matches!(path, RestorePath::Fresh))
        .with_member_restore_policy(MemberRestorePolicy::Eager)
        .resume()
        .await
        .expect("restore the recorded member eagerly");
    let rebuilt = take_one_build(&observations, "builder restore");
    assert_operator_handover(&rebuilt, after);
    let record = last_member_build(&service, &member).await;
    assert_eq!(record.tool_discovery, expected_discovery(after));
    let restored_session = resumed
        .resolve_bridge_session_id(&member)
        .await
        .expect("the restored member is bound to its session");
    assert_eq!(record.session_id, restored_session);
    assert_eq!(rebuilt.carried_session_id.as_ref(), Some(&restored_session));
    assert_eq!(record.resume_session_id.as_ref(), Some(&restored_session));
    assert_eq!(record.session_build_intent, rebuilt.session_build_intent);
    match path {
        RestorePath::Durable => {
            assert_eq!(restored_session, original_session);
            assert_eq!(
                rebuilt.session_build_intent,
                meerkat_core::SessionBuildIntent::Resume
            );
            assert_eq!(
                rebuilt.effective_resume_session_id.as_ref(),
                Some(&original_session)
            );
        }
        RestorePath::Fresh => {
            assert_ne!(restored_session, original_session);
            assert_eq!(
                rebuilt.session_build_intent,
                meerkat_core::SessionBuildIntent::Mint
            );
            assert_eq!(rebuilt.effective_resume_session_id, None);
        }
    }
    assert_eq!(
        rebuilt.operator.as_ref().unwrap().tool_definitions,
        first.operator.as_ref().unwrap().tool_definitions,
        "changing discovery preserves every ordered Operator definition"
    );
    crash_stop_and_release_routes(resumed).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn durable_restore_gains_the_current_roles_operator_discovery() {
    restore_follows_current_role("operator-durable-gains", RestorePath::Durable, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn durable_restore_drops_the_recorded_operator_discovery() {
    restore_follows_current_role("operator-durable-drops", RestorePath::Durable, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_restore_gains_the_current_roles_operator_discovery() {
    restore_follows_current_role("operator-fresh-gains", RestorePath::Fresh, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_restore_drops_the_recorded_operator_discovery() {
    restore_follows_current_role("operator-fresh-drops", RestorePath::Fresh, false).await;
}
