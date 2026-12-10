//! Whether a launch speaks for its composition, as the runtime answers it:
//! the mob machine's own value, read through the mob's handle.

use std::sync::Arc;

use super::{MobBootstrapSpec, MobRuntime};
use crate::mob_composition_manifest::CompositionAuthority;

/// A runtime over the persistent mob `mob_id` in `dir` (its store at
/// `mob.sqlite3`), launched with `authority`, its child mobs process-bound.
async fn runtime_launched_as(
    dir: &std::path::Path,
    mob_id: &str,
    authority: CompositionAuthority,
) -> MobRuntime {
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n"
    ))
    .expect("mob definition");
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("mob storage");
    let mut spec =
        MobBootstrapSpec::persistent(definition, storage, provenance, dir.to_path_buf(), 4)
            .await
            .expect("persistent spec")
            .with_composition_authority(authority)
            // The launches of this row follow one another over `dir` in this
            // process: process-bound child mobs take no claim of a child root
            // that the launch before still owns.
            .with_child_mob_storage(crate::ChildMobStorage::ProcessBound);
    spec.options.default_llm_client = Some(Arc::new(meerkat_client::TestClient::default()));
    MobRuntime::bootstrap(spec)
        .await
        .expect("bootstrap runtime")
}

/// The runtime's answer is the mob machine's. The launch seeds the machine
/// with whether its composition speaks, the mob's handle reads that value,
/// and the runtime keeps none of its own beside it. So a runtime made over
/// the handle of a mob answers what that mob's machine holds, as the runtime
/// of the launch that seeded it does: for a launch that speaks, and for one
/// that does not.
#[tokio::test]
async fn a_runtime_answers_for_its_composition_what_the_mobs_machine_holds() {
    let dir = tempfile::tempdir().expect("a state directory");
    let mob_id = "composition-answer";

    let speaking =
        runtime_launched_as(dir.path(), mob_id, CompositionAuthority::Authoritative).await;
    let read = speaking.handle().composition_authority();
    assert!(
        matches!(
            read,
            Ok(meerkat_mob::MobCompositionAuthority::Authoritative)
        ),
        "the launch seeded its mob's machine as speaking: {read:?}"
    );
    assert!(speaking.speaks_for_composition());
    assert!(
        MobRuntime::from_handle(speaking.handle()).speaks_for_composition(),
        "a runtime over that mob's handle answers what the machine holds"
    );
    speaking
        .handle()
        .shutdown()
        .await
        .expect("graceful shutdown");
    drop(speaking);

    let not_speaking =
        runtime_launched_as(dir.path(), mob_id, CompositionAuthority::NonAuthoritative).await;
    let read = not_speaking.handle().composition_authority();
    assert!(
        matches!(
            read,
            Ok(meerkat_mob::MobCompositionAuthority::NonAuthoritative)
        ),
        "the launch seeded its mob's machine as not speaking: {read:?}"
    );
    assert!(!not_speaking.speaks_for_composition());
    assert!(
        !MobRuntime::from_handle(not_speaking.handle()).speaks_for_composition(),
        "a runtime over that mob's handle answers what the machine holds"
    );
    // Its teardown reads the same value. The stop of a launch that does not
    // speak is the Shutdown, which closes the mob's admission; the mob's
    // Stop leaves it open.
    let stopped = not_speaking.stop_after_failed_startup().await;
    assert!(stopped.is_ok(), "{stopped:?}");
    assert!(
        not_speaking.handle().admission_closed().borrow().is_some(),
        "the stop of a launch that does not speak shuts its mob down"
    );
}

/// A runtime made over a handle that may not read the mob's state does not
/// speak for the mob's composition, whatever the mob's machine holds, and
/// ends nothing of the mob. The mob refuses such a handle the read of
/// whether its composition speaks. The runtime reads the refusal as "does
/// not speak" where it answers for its composition and where it chooses
/// what a terminal Shutdown of its keeps. Its stop after a failed startup
/// does not go by that reading: it answers the refusal, makes no Stop and
/// no Shutdown, and the mob's admission stays as it was. The launch's own
/// runtime, over the same mob, goes on speaking.
#[tokio::test]
async fn a_runtime_over_a_handle_that_may_not_read_the_mob_does_not_speak() {
    let dir = tempfile::tempdir().expect("a state directory");
    let speaking = runtime_launched_as(
        dir.path(),
        "composition-read-refused",
        CompositionAuthority::Authoritative,
    )
    .await;

    // A handle of the same mob whose principal holds no scope.
    let refused =
        speaking
            .handle()
            .with_command_authority(meerkat_mob::CommandAuthority::principal(
                meerkat_mob::MobControlPrincipal::Unresolved,
            ));
    let read = refused.composition_authority();
    assert!(
        matches!(
            &read,
            Err(meerkat_mob::MobError::ScopeDenied(denial))
                if denial.required == meerkat_mob::ControlScope::List
        ),
        "the mob refuses the read to a handle that may not read its state: {read:?}"
    );

    let over = MobRuntime::from_handle(refused);
    assert!(
        !over.speaks_for_composition(),
        "a refused read is read as not speaking"
    );
    assert!(
        speaking.speaks_for_composition(),
        "the mob's machine holds what the launch seeded, and the launch's own runtime reads it"
    );

    let deadline = std::time::Instant::now();
    let options = over.mob_shutdown_options(deadline);
    assert_eq!(
        (options.queued_inputs, options.deadline),
        (meerkat_mob::QueuedInputsOnShutdown::Keep, Some(deadline)),
        "its terminal Shutdown keeps every member's work as the store holds it"
    );

    // Its stop after a failed startup answers the mob's refusal and ends
    // nothing: a runtime that could not read the mob holds no right over
    // it. The mob's admission is open after it, as it was before.
    let stopped = over.stop_after_failed_startup().await;
    assert!(
        matches!(
            &stopped,
            Err(meerkat_mob::MobError::ScopeDenied(denial))
                if denial.required == meerkat_mob::ControlScope::List
        ),
        "the stop answers the refusal of the read: {stopped:?}"
    );
    assert!(
        speaking.handle().admission_closed().borrow().is_none(),
        "the mob's admission is as it was: open"
    );
    speaking
        .handle()
        .shutdown()
        .await
        .expect("graceful shutdown");
}
