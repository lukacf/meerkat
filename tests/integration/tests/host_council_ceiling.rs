// Tests committed source tool ceilings through a remote-host council.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../crates/meerkat-mob-mcp/tests/support/mod.rs"]
mod council_support;
#[path = "../../../crates/meerkat-mob/tests/forked_participant_host_ceiling.rs"]
mod host_ceiling;
use async_trait::async_trait;
use council_support::{CouncilFixture, ScriptedTurn, identity, participant_profile};
use futures::StreamExt;
use host_ceiling::support::{
    HostFixtureOptions, REAL_COMMS_TEST_LOCK, descriptor_to_bind_request, spawn_host_daemon_fixture,
};
use host_ceiling::{
    HIDDEN, HostTools, Script, Step, assert_load_refused, bound, results, witnessed_ceiling,
};
use meerkat_client::{LlmClient, LlmError, LlmRequest};
use meerkat_core::{Message, Provider};
use meerkat_mob::forked_participant::ForkedParticipantOwnerRoute;
use meerkat_mob::store::{ForkedParticipantStore, SqliteMobStores};
use meerkat_mob::{MobDefinition, MobRuntimeMode, ProfileBinding, ProfileName, SpawnMemberSpec};
use meerkat_mob_mcp::temporary_council::{
    MergeBackPolicy, TemporaryCouncilBounds, TemporaryCouncilParticipantSpec,
    TemporaryCouncilRequest,
};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct HeldClient {
    script: Arc<Script>,
    entered: Arc<tokio::sync::Semaphore>,
    release: Arc<tokio::sync::Semaphore>,
}
#[async_trait]
impl LlmClient for HeldClient {
    fn project_replay_messages(&self, m: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(m.to_vec())
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        let index = self.script.requests.lock().unwrap().len();
        let inner = self.script.stream(request);
        let held = index == 3 || index == 6;
        let entered = self.entered.clone();
        let release = self.release.clone();
        // Future flatten keeps this test on existing futures; no dependency addition.
        Box::pin(
            futures::stream::once(async move {
                if held {
                    entered.add_permits(1);
                    release
                        .acquire()
                        .await
                        .expect("test owns release gate")
                        .forget();
                }
                inner
            })
            .flatten(),
        )
    }
    fn provider(&self) -> Provider {
        Provider::Anthropic
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}
fn portable(id: &str) -> MobDefinition {
    let mut profile = participant_profile("host ceiling council participant");
    profile.skills = vec!["council-base".into()];
    profile.external_addressable = true;
    let mut definition = MobDefinition::explicit(id);
    if let Some(external) = definition.backend.external.as_mut() {
        external.supervisor_bridge = None;
    }
    definition.profiles.insert(
        ProfileName::from("participant"),
        ProfileBinding::Inline(Box::new(profile)),
    );
    definition.skills.insert(
        "council-base".into(),
        meerkat_mob::definition::SkillSource::Inline {
            content: "Answer the assigned council prompt concisely.".into(),
        },
    );
    definition
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_host_council_keeps_source_inherited_ceiling() {
    let _lock = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = CouncilFixture::new_with(
        |_| ScriptedTurn::Text("local controller".into()),
        |state, _| {
            let acceptor = meerkat_mob::ControllingAcceptorConfig::for_session_service(
                "127.0.0.1:0".parse().unwrap(),
                None,
                state.session_service(),
            );
            state.with_controlling_acceptor(acceptor)
        },
    );
    let tools = Arc::new(HostTools::new());
    let authority = witnessed_ceiling(tools.clone()).await;
    let expected = json!({"filter":authority.filter(),"witnesses":authority.witnesses()});
    let script = Arc::new(Script {
        steps: vec![
            Step::Load,
            Step::Call,
            Step::End,
            Step::Call,
            Step::Load,
            Step::Call,
            Step::End,
        ],
        requests: Mutex::new(vec![]),
    });
    let entered = Arc::new(tokio::sync::Semaphore::new(0));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let client = Arc::new(HeldClient {
        script: script.clone(),
        entered: entered.clone(),
        release: release.clone(),
    });
    let source_mob_id = fixture.source_mob_id();
    let capdir = tempfile::tempdir().unwrap();
    let capstores = SqliteMobStores::open(capdir.path().join("capabilities.sqlite")).unwrap();
    let capstore: Arc<dyn ForkedParticipantStore> = Arc::new(capstores.forked_participant_store());
    let mut opts = HostFixtureOptions::named("private-council-host")
        .with_member_build()
        .with_forked_participant_substrate(
            capstore,
            meerkat_core::mob_realm_id(source_mob_id.as_str()).unwrap(),
        );
    opts.record_member_creates = true;
    opts.member_llm_client = Some(client);
    let host = spawn_host_daemon_fixture(opts).await.unwrap();
    let before_build = Arc::new(Mutex::new(Vec::new()));
    let captures = before_build.clone();
    let host_tools = tools.clone();
    host.failing_create
        .as_ref()
        .unwrap()
        .set_build_customizer(Arc::new(move |build| {
            let binding = build.mob_member_binding.as_ref().unwrap();
            if binding.member == "host-source"
                && build.session_build_intent() == meerkat_core::SessionBuildIntent::Mint
            {
                build.initial_tool_visibility_state = Some(authority.clone());
            } else {
                assert!(
                    build.initial_tool_visibility_state.is_none(),
                    "no child regrant"
                );
            }
            if binding.member == "host-branch" {
                let session = build
                    .resume_session
                    .as_ref()
                    .expect("actual stored fork enters real owner");
                captures
                    .lock()
                    .unwrap()
                    .push((session.id().clone(), bound(session)));
            }
            assert!(
                build.external_tools.is_none(),
                "fixture does not replace an existing tool surface"
            );
            build.external_tools = Some(host_tools.clone());
        }));
    fixture
        .state
        .mob_create_definition_with_owner_bridge_session(
            portable(source_mob_id.as_str()),
            meerkat_core::SessionId::new(),
            false,
            false,
        )
        .await
        .unwrap();
    let source = fixture.state.handle_for(&source_mob_id).await.unwrap();
    let binding = source
        .bind_host(descriptor_to_bind_request(&host.current_descriptor()))
        .await
        .unwrap();
    source
        .spawn_spec(
            SpawnMemberSpec::new("participant", "host-source")
                .with_runtime_mode(MobRuntimeMode::TurnDriven)
                .with_placement(binding.host_id.clone().into()),
        )
        .await
        .unwrap();
    let source_member = source.member(&identity("host-source")).await.unwrap();
    let turn_spec = meerkat_mob::BoundedResultSpec::new("host-council-source", 1024).unwrap();
    let source_turn = source_member
        .start_turn_bounded(
            "try the denied host callback",
            meerkat_core::types::HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
            turn_spec.clone(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), source_turn.wait_bounded(turn_spec))
        .await
        .unwrap()
        .unwrap();
    drop(source_member);
    assert_eq!(
        tools.effects.load(Ordering::SeqCst),
        0,
        "source bound actually enforced"
    );
    let source_id = meerkat_core::SessionId::parse(
        &host
            .host_binding_record(source_mob_id.as_str())
            .await
            .materialized["host-source"]
            .session_id,
    )
    .unwrap();
    let service = host.member_session_service();
    let source_record = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bound(&source_record), Some(expected.clone()));
    let request = TemporaryCouncilRequest::new(
        fixture.council_id("private-host-ceiling"),
        portable("template"),
        vec![TemporaryCouncilParticipantSpec::new(
            0,
            "host",
            source_mob_id.clone(),
            identity("host-source"),
            identity("host-branch"),
            ProfileName::from("participant"),
        )],
        "Attempt the callback and finish.",
        TemporaryCouncilBounds::relative(Duration::from_secs(90), 1, 1024),
        MergeBackPolicy::NoMerge,
    );
    let coordinator = fixture.state.temporary_council();
    let running = tokio::spawn(async move { coordinator.run(request).await });
    tokio::time::timeout(Duration::from_secs(30), entered.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    let (child_id, stored_before_build) = before_build.lock().unwrap().last().unwrap().clone();
    let restored = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    release.add_permits(1);
    tokio::time::timeout(Duration::from_secs(30), entered.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    let after_tools = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    release.add_permits(1);
    let outcome = tokio::time::timeout(Duration::from_secs(45), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let source_after = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    source.shutdown().await.unwrap();
    drop(source);
    fixture.teardown().await;
    host.shutdown().await;
    let requests = script.requests.lock().unwrap();
    assert_eq!(requests.len(), 7);
    let first = results(&requests[4], 3);
    let last = results(&requests[6], 5);
    let provenance = outcome.result.participants[0].capability.as_ref().unwrap();
    println!(
        "HOST_COUNCIL_CEILING_RECEIPT {}",
        json!({"source_id":source_id,"child_id":child_id,
        "before_build_child_bound":stored_before_build,"restored_child_bound":bound(&restored),
        "after_tools_child_bound":bound(&after_tools),"host_effects":tools.effects.load(Ordering::SeqCst),
        "child_tools":requests[3..].iter().map(|r| &r.tools).collect::<Vec<_>>(),
        "first_call":first,"load":results(&requests[5],4),"last_call":last,
        "result":outcome.result,"cleanup":outcome.cleanup,"replayed":outcome.replayed})
    );
    assert!(
        matches!(&provenance.owner_route,ForkedParticipantOwnerRoute::Host{host_id,..} if host_id.as_str()==binding.host_id)
    );
    assert_eq!(provenance.fork_session_id, child_id);
    assert_eq!(
        outcome.result.exit_reason,
        meerkat_mob::temporary_council::TemporaryCouncilExitReason::Completed
    );
    assert_eq!(outcome.result.rounds_completed, 1);
    assert_eq!(outcome.result.exchanges.len(), 1);
    assert!(outcome.result.exchanges[0].completed_text().is_some());
    assert!(outcome.cleanup.settled());
    assert_eq!(bound(&source_after), Some(expected.clone()));
    assert_eq!(
        stored_before_build,
        Some(expected.clone()),
        "council must receive persisted bound before real owner build"
    );
    assert_eq!(bound(&restored), Some(expected.clone()));
    assert_eq!(bound(&after_tools), Some(expected));
    for request in &requests[..] {
        assert!(!request.tools.iter().any(|n| n == HIDDEN));
    }
    assert_load_refused(&results(&requests[5], 4));
    assert_eq!(first.len(), 1);
    assert_eq!(last.len(), 1);
    for result in [&first[0], &last[0]] {
        assert!(result.is_error);
        assert!(result.text_content().contains("access_denied"));
    }
    assert_eq!(tools.effects.load(Ordering::SeqCst), 0);
}
