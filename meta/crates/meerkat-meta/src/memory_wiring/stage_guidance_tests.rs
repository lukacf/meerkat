//! Stage guidance through stack assembly: the options a stack is assembled
//! with reach its Distiller and its Steward, each stage its own, and the
//! doors that take no options assemble engines without guidance.

use super::*;
use crate::memory::{DistillerOptions, StageGuidance, StewardOptions, StewardWriteScopes};

fn both_engines() -> MemoryEnginesConfig {
    MemoryEnginesConfig {
        distiller: DistillerConfig {
            enabled: true,
            ..Default::default()
        },
        steward: StewardConfig {
            enabled: true,
            ..Default::default()
        },
    }
}

/// An open store and the seams of a stack under `state`.
fn store_and_seams(state: std::path::PathBuf) -> (Arc<dyn AgentMemoryProvider>, MemoryStackSeams) {
    let provider: Arc<dyn AgentMemoryProvider> =
        Arc::new(SqliteAgentMemoryStore::open(state.join("agent-memory")).expect("memory store"));
    let transcripts: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
    let seams = MemoryStackSeams {
        persistent_state: Some(state),
        transcript_store: Some(transcripts),
        event_sink: Some(Arc::new(crate::memory::events::CollectingEventSink::new())),
        ..Default::default()
    };
    (provider, seams)
}

fn guidance_of(stack: &AgentMemoryStack) -> (Option<StageGuidance>, Option<StageGuidance>) {
    (
        stack
            .distiller
            .as_ref()
            .expect("the Distiller is enabled")
            .guidance()
            .cloned(),
        stack
            .steward
            .as_ref()
            .expect("the Steward is enabled")
            .guidance()
            .cloned(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_options_a_stack_is_assembled_with_reach_its_engines() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let for_distiller =
        StageGuidance::new("Delivery dates belong in the order system.").expect("guidance");
    let for_steward =
        StageGuidance::new("Keep supplier contacts; drop meeting notes.").expect("guidance");
    let options = MemoryEnginesOptions::default()
        .with_distiller(DistillerOptions::default().with_guidance(for_distiller.clone()))
        .with_steward(StewardOptions::default().with_guidance(for_steward.clone()));

    let (provider, seams) = store_and_seams(dir.path().join("both"));
    let stack = attach_memory_engines_with_options(
        provider,
        &AgentMemoryConfig::default(),
        &both_engines(),
        seams,
        None,
        StewardWriteScopes::OwnIdentity,
        options,
    )
    .expect("the stack assembles");
    assert_eq!(
        guidance_of(&stack),
        (Some(for_distiller.clone()), Some(for_steward)),
        "each stage holds its own guidance"
    );
    assert_eq!(
        stack
            .steward
            .as_ref()
            .expect("the Steward is enabled")
            .write_scopes_in_tests(),
        StewardWriteScopes::OwnIdentity,
        "the write limit is the one the door was given"
    );

    // Guidance for one stage is guidance for that stage alone.
    let (provider, seams) = store_and_seams(dir.path().join("one"));
    let stack = attach_memory_engines_with_options(
        provider,
        &AgentMemoryConfig::default(),
        &both_engines(),
        seams,
        None,
        StewardWriteScopes::All,
        MemoryEnginesOptions::default()
            .with_distiller(DistillerOptions::default().with_guidance(for_distiller.clone())),
    )
    .expect("the stack assembles");
    assert_eq!(guidance_of(&stack), (Some(for_distiller), None));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_doors_that_take_no_options_assemble_engines_without_guidance() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let config = AgentMemoryConfig::default();
    let engines = both_engines();

    let (provider, seams) = store_and_seams(dir.path().join("plain"));
    let plain = attach_memory_engines(provider, &config, &engines, seams).expect("plain");
    let (provider, seams) = store_and_seams(dir.path().join("auth"));
    let with_auth =
        attach_memory_engines_with_provider_auth(provider, &config, &engines, seams, None)
            .expect("with provider auth");
    let (provider, seams) = store_and_seams(dir.path().join("scopes"));
    let with_scopes = attach_memory_engines_with_write_scopes(
        provider,
        &config,
        &engines,
        seams,
        None,
        StewardWriteScopes::OwnIdentity,
    )
    .expect("with write scopes");
    let (provider, seams) = store_and_seams(dir.path().join("default-options"));
    let with_default_options = attach_memory_engines_with_options(
        provider,
        &config,
        &engines,
        seams,
        None,
        StewardWriteScopes::All,
        MemoryEnginesOptions::default(),
    )
    .expect("with default options");

    for (door, stack) in [
        ("attach_memory_engines", &plain),
        ("attach_memory_engines_with_provider_auth", &with_auth),
        ("attach_memory_engines_with_write_scopes", &with_scopes),
        ("attach_memory_engines_with_options", &with_default_options),
    ] {
        assert_eq!(guidance_of(stack), (None, None), "{door}");
    }
}
