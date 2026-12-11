//! A mob member whose build leaves a preloaded skill out.
//!
//! A member is built on a session its mob assigned beforehand, so a
//! preloaded skill that does not resolve does not fail its spawn: the member
//! starts without that skill. In a mob the report is the member's
//! `skill_resolution_failed` event and nothing else. The event is published
//! when the member's build ends, so the member's event stream has it for a
//! member that has run no turn, and the answer of the spawn does not grow.
//!
//! The row drives a mob over the real agent factory. The factory's builder
//! is wrapped so that every build asks for one more preloaded skill, which
//! no source has: a mob preloads only the skills built into the binary, and
//! those resolve in a test build.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use meerkat::{AgentFactory, Config, FactoryAgentBuilder};
use meerkat_core::comms::SessionEventCursor;
use meerkat_core::service::{CreateSessionRequest, SessionError};
use meerkat_core::skills::{SkillKey, SkillName};
use meerkat_core::{AgentEvent, SkillResolutionFailureReason};
use meerkat_mob::{
    AgentIdentity, MobBuilder, MobDefinition, MobId, MobRuntimeMode, MobStorage, Profile,
    ProfileBinding, ProfileName, SpawnMemberSpec, ToolConfig,
};
use meerkat_session::{PersistentSessionService, SessionAgentBuilder};
use meerkat_store::{JsonlStore, StoreAdapter};

/// Builds as the factory does, after adding to the build one preloaded
/// skill that no source has.
struct AsksForASkillNoSourceHas {
    inner: FactoryAgentBuilder,
    missing: SkillKey,
}

#[async_trait::async_trait]
impl SessionAgentBuilder for AsksForASkillNoSourceHas {
    type Agent = <FactoryAgentBuilder as SessionAgentBuilder>::Agent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        <FactoryAgentBuilder as SessionAgentBuilder>::session_comms_identity_root(&self.inner)
    }

    async fn model_supports_inline_video(
        &self,
        identity: &meerkat_core::SessionLlmIdentity,
    ) -> Option<bool> {
        <FactoryAgentBuilder as SessionAgentBuilder>::model_supports_inline_video(
            &self.inner,
            identity,
        )
        .await
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<Self::Agent, SessionError> {
        <FactoryAgentBuilder as SessionAgentBuilder>::build_agent(&self.inner, req, event_tx).await
    }

    async fn build_agent_taking_tools(
        &self,
        req: &mut CreateSessionRequest,
        event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<Self::Agent, SessionError> {
        req.build
            .as_mut()
            .expect("a member build has build options")
            .preload_skills
            .get_or_insert_with(Vec::new)
            .push(self.missing.clone());
        <FactoryAgentBuilder as SessionAgentBuilder>::build_agent_taking_tools(
            &self.inner,
            req,
            event_tx,
        )
        .await
    }

    async fn abort_absent_session_compaction_stages(
        &self,
        session_id: &meerkat_core::SessionId,
    ) -> Result<(), SessionError> {
        <FactoryAgentBuilder as SessionAgentBuilder>::abort_absent_session_compaction_stages(
            &self.inner,
            session_id,
        )
        .await
    }

    async fn finalize_absent_session_compaction_stages(
        &self,
        session_id: &meerkat_core::SessionId,
        projections: &[meerkat_core::memory::CompactionProjectionId],
    ) -> Result<Vec<Vec<meerkat_core::memory::MemoryRecord>>, SessionError> {
        <FactoryAgentBuilder as SessionAgentBuilder>::finalize_absent_session_compaction_stages(
            &self.inner,
            session_id,
            projections,
        )
        .await
    }
}

/// A session service over the real factory under `state`, whose builds ask
/// for `missing` as well.
fn service_asking_for(
    state: &Path,
    missing: SkillKey,
) -> Arc<PersistentSessionService<AsksForASkillNoSourceHas>> {
    // The factory reads the project instructions of both directories.
    for dir in [state.join("project"), state.join("context")] {
        std::fs::create_dir_all(&dir).expect("create the project and context directories");
        std::fs::write(dir.join("AGENTS.md"), "# Fixture\n\nA scripted model.\n")
            .expect("write the project instructions");
    }
    let factory = AgentFactory::new(state.join("factory-store"))
        .user_config_root(state.join("user-config"))
        .runtime_root(state.join("runtime-state"))
        .project_root(state.join("project"))
        .context_root(state.join("context"))
        .builtins(true)
        .comms(true);
    let client: Arc<dyn meerkat_client::LlmClient> = Arc::new(
        meerkat_client::TestClient::for_provider(meerkat_core::Provider::OpenAI),
    );
    let mut builder = FactoryAgentBuilder::new(factory, Config::default());
    builder.default_llm_client = Some(client);
    let store = Arc::new(JsonlStore::new(state.join("sessions-jsonl")));
    builder.default_session_store = Some(Arc::new(StoreAdapter::new(store.clone())));
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
        meerkat_runtime::store::SqliteRuntimeStore::new_whole_blob(state.join("realm.sqlite3"))
            .expect("open the runtime store"),
    );
    let store: Arc<dyn meerkat::SessionStore> = store;
    Arc::new(PersistentSessionService::new(
        AsksForASkillNoSourceHas {
            inner: builder,
            missing,
        },
        8,
        store,
        runtime_store,
        Arc::new(meerkat_store::MemoryBlobStore::default()),
    ))
}

/// A mob with one profile, `worker`: a member that runs a turn only when it
/// is sent work.
fn mob_definition() -> MobDefinition {
    let mut definition = MobDefinition::explicit(MobId::from(format!(
        "preload-mob-{}",
        meerkat_core::time_compat::new_uuid_v7()
    )));
    definition.profiles = BTreeMap::from([(
        ProfileName::from("worker"),
        ProfileBinding::Inline(Box::new(Profile {
            model_fallback: None,
            model: "gpt-5.4".to_string(),
            provider: None,
            self_hosted_server_id: None,
            auth_binding: None,
            image_generation_provider: None,
            auto_compact_threshold: None,
            resume_overrides: Vec::new(),
            skills: vec![],
            tools: ToolConfig {
                comms: true,
                ..Default::default()
            },
            peer_description: "Waits for work".to_string(),
            external_addressable: true,
            backend: None,
            runtime_mode: MobRuntimeMode::TurnDriven,
            max_inline_peer_notifications: None,
            output_schema: None,
            provider_params: None,
            durable: false,
        })),
    )]);
    definition
}

/// A member whose build left a preloaded skill out is spawned. The spawn's
/// answer says nothing of the skill, and the member's event stream, read
/// from its first event, names it before the member has run any turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_whose_build_left_a_skill_out_says_which_on_its_event_stream() {
    let temp = tempfile::tempdir().expect("fixture storage");
    let state = temp
        .path()
        .canonicalize()
        .expect("absolute fixture storage");
    let missing = SkillKey::builtin(SkillName::parse("nonexistent-skill").expect("a skill name"));
    let service = service_asking_for(&state, missing.clone());
    let handle = MobBuilder::new(mob_definition(), MobStorage::in_memory())
        .with_session_service(service)
        .with_default_llm_client(Arc::new(meerkat_client::TestClient::for_provider(
            meerkat_core::Provider::OpenAI,
        )))
        .create()
        .await
        .expect("create the mob");
    let member = AgentIdentity::from("w-1");

    let spawned = handle
        .spawn_spec(SpawnMemberSpec::new("worker", member.clone()))
        .await
        .expect("the member is spawned although one preloaded skill did not resolve");
    assert!(
        !format!("{spawned:?}").contains("nonexistent-skill"),
        "the answer of the spawn says nothing of the skill: {spawned:?}"
    );

    let mut events = handle
        .subscribe_agent_events_from(&member, SessionEventCursor::Earliest)
        .await
        .expect("the member's event stream from its first event")
        .stream;
    let (skill_key, reason) = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let envelope = events
                .next()
                .await
                .expect("the member's event stream stays open");
            match envelope.payload {
                AgentEvent::SkillResolutionFailed { skill_key, reason } => {
                    break (skill_key, reason);
                }
                AgentEvent::RunStarted { .. } => {
                    panic!("the member runs no turn in this row")
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the member's event stream names the skill its build left out, with no turn run");
    assert_eq!(skill_key, Some(missing.clone()));
    assert_eq!(
        reason,
        SkillResolutionFailureReason::NotFound { key: missing }
    );

    handle.shutdown().await.expect("the mob stops");
}
