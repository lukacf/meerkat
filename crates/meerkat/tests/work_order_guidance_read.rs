#![cfg(all(
    feature = "session-store",
    feature = "memory-store",
    feature = "skills",
    feature = "workgraph"
))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::large_futures
)]
//! The guidance read of a session service: where a session stands with the
//! work order guidance, read from its committed document.
//!
//! The persistent service answers from the session's committed document
//! without waking it: a session created by a build whose tools include the
//! order tools reads given at birth, a spec-pinned one reads deferred, a
//! session without the order tools holds no record, and a session that does
//! not exist is refused.

use std::sync::Arc;

use meerkat::{
    AgentFactory, Config, CreateSessionRequest, PersistenceBundle, build_persistent_service,
};
use meerkat_core::service::{
    HostPromptSections, InitialTurnPolicy, SessionBuildOptions, SessionGuidanceReadError,
    SessionServiceGuidanceExt,
};
use meerkat_core::{
    AgentToolDispatcher, AuthBindingRef, BindingId, DeferredPromptPolicy, GuidanceDeferReason,
    GuidanceRoad, RealmId, SessionError, SessionGuidanceStatus, SessionId, SessionService,
    ToolCategoryOverride,
};
use meerkat_store::MemoryBlobStore;

fn auth_binding() -> AuthBindingRef {
    AuthBindingRef {
        realm: RealmId::parse("default").expect("default realm id"),
        binding: BindingId::parse("default_openai").expect("default openai binding"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    }
}

/// The WorkGraph tools of a build, with or without the nine order tools.
fn workgraph_tools(order_tools: bool) -> Arc<dyn AgentToolDispatcher> {
    let surface = meerkat::WorkGraphToolSurface::new(meerkat::WorkGraphService::new(Arc::new(
        meerkat::MemoryWorkGraphStore::new(),
    )));
    if order_tools {
        Arc::new(surface.with_order_tools())
    } else {
        Arc::new(surface)
    }
}

/// A session created with its first turn deferred: nothing runs.
fn create_request(order_tools: bool, sections: HostPromptSections) -> CreateSessionRequest {
    CreateSessionRequest {
        injected_context: Vec::new(),
        model: "gpt-5.4".to_string(),
        prompt: "a first request".to_string().into(),
        system_prompt: meerkat::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: InitialTurnPolicy::Defer,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build: Some(SessionBuildOptions {
            auth_binding: Some(auth_binding()),
            override_workgraph: ToolCategoryOverride::Enable,
            realm_id: Some(RealmId::parse("default").expect("a realm")),
            workgraph_namespace_grant: Some(
                meerkat::WorkGraphNamespaceGrant::new("default", "default").unwrap(),
            ),
            workgraph_tools: Some(workgraph_tools(order_tools)),
            host_prompt_sections: sections,
            ..Default::default()
        }),
        labels: None,
    }
}

type Service = meerkat::PersistentSessionService<meerkat::FactoryAgentBuilder>;

fn service(temp: &tempfile::TempDir) -> Service {
    let persistence = PersistenceBundle::new(
        Arc::new(meerkat::MemoryStore::new()),
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
        Arc::new(MemoryBlobStore::new()),
    )
    .expect("construct runtime authority");
    let factory = AgentFactory::new(temp.path().join("sessions")).builtins(false);
    let mut config = Config::default();
    let section =
        meerkat_core::RealmConfigSection::from_inline_api_keys(&[("openai", "test-openai-key")]);
    config.realm.insert("default".to_string(), section);
    build_persistent_service(factory, config, 4, persistence)
        .expect("compose the persistent service")
}

/// A session a build creates with the order tools reads given at birth from
/// its committed document, at the product's version and digest.
#[tokio::test]
async fn a_new_session_with_the_order_tools_reads_given_at_birth() {
    let temp = tempfile::tempdir().unwrap();
    let service = service(&temp);
    let created = service
        .create_session(create_request(true, HostPromptSections::Full))
        .await
        .expect("a session with the order tools");

    let read = service
        .read_session_guidance(&created.session_id)
        .await
        .expect("the guidance read");
    assert_eq!(read.guidance.len(), 1, "{read:?}");
    let record = &read.guidance[0];
    assert_eq!(record.guidance, meerkat::WORK_ORDER_GUIDANCE_SKILL);
    assert_eq!(
        record.status,
        SessionGuidanceStatus::Given {
            road: GuidanceRoad::Birth
        }
    );
    assert_eq!(
        record.version,
        u64::from(meerkat::WORK_ORDER_GUIDANCE_VERSION)
    );
    assert_eq!(
        record.content_sha256,
        meerkat::WORK_ORDER_GUIDANCE_VERSIONS
            .last()
            .expect("the version table has a row")
            .content_sha256
    );
}

/// A spec-pinned session that has not run yet reads deferred, awaiting its
/// first run, from its committed document: its first prompt does not hold
/// the text and its first fresh run gives it.
#[tokio::test]
async fn a_spec_pinned_session_that_has_not_run_reads_deferred() {
    let temp = tempfile::tempdir().unwrap();
    let service = service(&temp);
    let created = service
        .create_session(create_request(true, HostPromptSections::SpecPinned))
        .await
        .expect("a spec-pinned session with the order tools");

    let read = service
        .read_session_guidance(&created.session_id)
        .await
        .expect("the guidance read");
    assert_eq!(
        read.guidance
            .iter()
            .map(|record| record.status)
            .collect::<Vec<_>>(),
        vec![SessionGuidanceStatus::Deferred {
            reason: GuidanceDeferReason::AwaitingFirstRun
        }]
    );
}

/// A host that replaces the first prompt of a session born with the text
/// replaces the text with it: the session's committed document then reads
/// deferred, at the same version and digest, and its next fresh run gives
/// the text.
#[tokio::test]
async fn a_host_that_replaces_the_first_prompt_leaves_the_session_owed_the_text() {
    use meerkat_core::service::SessionServiceTranscriptEditExt;

    let temp = tempfile::tempdir().unwrap();
    let service = service(&temp);
    let created = service
        .create_session(create_request(true, HostPromptSections::Full))
        .await
        .expect("a session with the order tools");
    let born = service
        .read_session_guidance(&created.session_id)
        .await
        .expect("the guidance read");

    let updated = service
        .update_system_prompt(
            &created.session_id,
            meerkat_core::SystemPromptUpdateRequest {
                key: meerkat_core::types::SystemPromptKey::new("primary").expect("a prompt key"),
                expected_version: None,
                target_message_index: Some(0),
                content: "The host's own prompt.".to_string(),
                actor: Some("host".to_string()),
                expected_parent_revision: None,
            },
        )
        .await
        .expect("the host replaces the first prompt");
    assert_eq!(updated.message_index, 0);

    let read = service
        .read_session_guidance(&created.session_id)
        .await
        .expect("the guidance read");
    assert_eq!(read.guidance.len(), 1, "{read:?}");
    assert_eq!(
        read.guidance[0].status,
        SessionGuidanceStatus::Deferred {
            reason: GuidanceDeferReason::AwaitingRunStart
        }
    );
    assert_eq!(
        (read.guidance[0].version, &read.guidance[0].content_sha256),
        (born.guidance[0].version, &born.guidance[0].content_sha256),
        "the version and digest that are due are the ones that were given"
    );
}

/// A session whose build composed no order tool holds no record, and a
/// session that does not exist is refused as not found.
#[tokio::test]
async fn a_session_without_the_order_tools_reads_no_record_and_a_missing_one_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let service = service(&temp);
    let created = service
        .create_session(create_request(false, HostPromptSections::Full))
        .await
        .expect("a session without the order tools");
    let read = service
        .read_session_guidance(&created.session_id)
        .await
        .expect("the guidance read");
    assert!(read.guidance.is_empty(), "{read:?}");

    let missing = service.read_session_guidance(&SessionId::new()).await;
    assert!(
        matches!(
            missing,
            Err(SessionGuidanceReadError::Session(
                SessionError::NotFound { .. }
            ))
        ),
        "{missing:?}"
    );
}
