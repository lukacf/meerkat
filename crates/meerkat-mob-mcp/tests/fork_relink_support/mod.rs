//! What the fork_off re-link rows share: the rows of `tests/fork_relink.rs`
//! and the unit rows of `src/fork_relink_test_door_rows.rs`, which drive the
//! doors only a test build of the library has. Each of the two mounts the
//! fixtures of `tests/support` as `support` beside this module.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use meerkat_mob::{
    AgentIdentity, ForkChildRunOutcome, ForkJobBinding, ProfileName, SpawnMemberSpec,
};
use meerkat_mob_mcp::fork_relink::ForkRelinkAction;

use super::support::{self, CouncilFixture, ScriptedTurn};

pub(super) const CHILD_REPLY: &str = "RELINKED-REPLY-4K";
pub(super) const CHILD_TASK: &str = "reply with the token";

pub(super) async fn forker_session(fixture: &CouncilFixture) -> meerkat_core::SessionId {
    fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .expect("handle")
        .resolve_bridge_session_id(&AgentIdentity::from("forker"))
        .await
        .expect("forker session")
}

pub(super) fn child_spec(child: &str) -> SpawnMemberSpec {
    let mut spec =
        SpawnMemberSpec::new(ProfileName::from("participant"), AgentIdentity::from(child));
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    spec.initial_message = Some(meerkat_core::types::ContentInput::Text(
        CHILD_TASK.to_string(),
    ));
    spec
}

pub(super) async fn completion_records(
    fixture: &CouncilFixture,
    session: &meerkat_core::SessionId,
    job_id: &str,
) -> usize {
    let persisted = <meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder> as meerkat_mob::MobSessionService>::load_persisted_session(
        fixture.service.as_ref(),
        session,
    )
    .await
    .expect("load forker session")
    .expect("forker session exists");
    persisted
        .messages()
        .iter()
        .filter(|message| is_completion_record(message, job_id))
        .count()
}

/// Whether `message` is the durable completion record of fork_off job
/// `job_id`.
pub(super) fn is_completion_record(message: &meerkat_core::Message, job_id: &str) -> bool {
    match message {
        meerkat_core::Message::SystemNotice(notice) => notice.blocks.iter().any(|block| {
            matches!(
                block,
                meerkat_core::types::SystemNoticeBlock::BackgroundJob {
                    job_id: recorded,
                    display_name: Some(tool),
                    persisted: true,
                    ..
                } if recorded == job_id && tool == "fork_off"
            )
        }),
        _ => false,
    }
}

/// The re-link delivery for the fixture's runtime: no owner hook, and only
/// the child's own mob to find the owner in.
pub(super) fn relink_delivery(
    fixture: &CouncilFixture,
) -> meerkat_mob_mcp::fork_relink::RelinkDelivery {
    meerkat_mob_mcp::fork_relink::RelinkDelivery::from_state(&fixture.state).without_managed_mobs()
}

/// Wait until job `job_id`'s completion record is in `session`: delivery
/// admits it as the owner's next turn input, which commits with that turn.
pub(super) async fn await_completion_record(
    fixture: &CouncilFixture,
    session: &meerkat_core::SessionId,
    job_id: &str,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while completion_records(fixture, session, job_id).await == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the completion record never landed"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The text of job `job_id`'s completion record(s) in `session`.
pub(super) async fn completion_record_text(
    fixture: &CouncilFixture,
    session: &meerkat_core::SessionId,
    job_id: &str,
) -> String {
    let persisted = <meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder> as meerkat_mob::MobSessionService>::load_persisted_session(
        fixture.service.as_ref(),
        session,
    )
    .await
    .expect("load forker session")
    .expect("forker session exists");
    persisted
        .messages()
        .iter()
        .filter(|message| is_completion_record(message, job_id))
        .map(|message| format!("{message:?}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The outcome JSON job `job_id`'s completion record in `session` carries.
pub(super) async fn completion_record_outcome(
    fixture: &CouncilFixture,
    session: &meerkat_core::SessionId,
    job_id: &str,
) -> serde_json::Value {
    let persisted = <meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder> as meerkat_mob::MobSessionService>::load_persisted_session(
        fixture.service.as_ref(),
        session,
    )
    .await
    .expect("load forker session")
    .expect("forker session exists");
    let detail = persisted
        .messages()
        .iter()
        .filter(|message| is_completion_record(message, job_id))
        .find_map(|message| match message {
            meerkat_core::Message::SystemNotice(notice) => {
                notice.blocks.iter().find_map(|block| match block {
                    meerkat_core::types::SystemNoticeBlock::BackgroundJob { detail, .. } => {
                        detail.clone()
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .expect("the completion record carries its outcome");
    serde_json::from_str(&detail).expect("the outcome is JSON")
}

/// The custodian dies with the "old process": the run's supervisor ends
/// where it waits, as a process exit ends it, before the gated turn reaches
/// an outcome. Nothing but the re-link then acts on the turn's end: a live
/// supervisor would settle or retire the child itself (for a failed turn,
/// `retire_failed_fork_child`), racing what the re-link decides. The child,
/// its session and the runtime stay, as a restart finds them. Every caller
/// holds the turn in its `TurnGate`, so the supervisor cannot have settled.
pub(super) async fn end_old_process_supervisor(run: meerkat_mob::ForkChildRun) {
    assert_eq!(
        run.end_supervisor_as_process_exit_for_test().await,
        meerkat_mob::ForkSupervisorExitForTest::EndedBeforeOutcome,
        "the gated turn has no outcome yet"
    );
}

/// A fork child of `forker` that finished in this process and whose outcome
/// was never delivered, as if the process had died right after the child's
/// turn: the job is bound to the forker's session and no custodian runs.
pub(super) async fn a_finished_fork_child_never_delivered(
    fixture: &CouncilFixture,
    owner: &meerkat_core::SessionId,
    child: &str,
    job_id: &str,
) {
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .expect("the source mob's handle");
    let (_fork, run) = handle
        .fork_member_then_run_detached(
            &AgentIdentity::from("forker"),
            child_spec(child),
            None,
            "fork_off_result",
            16 * 1024,
            meerkat_core::DurableForkSourceAdmission::CallerTurn,
            None,
            Some(ForkJobBinding {
                job_id: job_id.to_string(),
                owner_session_id: owner.clone(),
                retained_work: None,
            }),
        )
        .await
        .expect("fork");
    assert!(matches!(
        run.outcome().await,
        Some(ForkChildRunOutcome::Completed(_))
    ));
    assert_eq!(completion_records(fixture, owner, job_id).await, 0);
}

/// The re-link delivered the outcome of job `job_id` to `owner` once: the
/// record is in the forker's transcript with the child's reply, an explicit
/// pass finds it delivered, and no second record follows.
pub(super) async fn assert_relinked_exactly_once(
    fixture: &CouncilFixture,
    restarted: &Arc<meerkat_mob_mcp::MobMcpState>,
    owner: &meerkat_core::SessionId,
    job_id: &str,
) {
    await_completion_record(fixture, owner, job_id).await;
    assert!(
        completion_record_text(fixture, owner, job_id)
            .await
            .contains(CHILD_REPLY)
    );
    let reports = restarted.relink_restored_fork_children().await;
    assert_eq!(
        reports
            .iter()
            .find(|report| report.job_id == job_id)
            .map(|report| report.action.clone()),
        Some(ForkRelinkAction::AlreadyDelivered)
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        completion_records(fixture, owner, job_id).await,
        1,
        "delivered exactly once"
    );
}

/// A fresh id for a host's default mob.
pub(super) fn fresh_launch_id() -> meerkat_mob::MobId {
    meerkat_mob::MobId::from(format!(
        "fork-launch-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ))
}

/// Declare `launch` as the host's default mob, its store a file beside the
/// fixture's state root.
pub(super) fn declare_launch(
    state: meerkat_mob_mcp::MobMcpState,
    state_root: &std::path::Path,
    launch: &meerkat_mob::MobId,
) -> meerkat_mob_mcp::MobMcpState {
    state
        .with_default_mob(meerkat_mob_mcp::DefaultMobDeclaration::persistent(
            launch.clone(),
            state_root
                .parent()
                .expect("the fixture root")
                .join("launch.sqlite3"),
        ))
        .expect("the default mob is declared once")
}

/// A host whose launch served its default mob `launch`, with a forker
/// seated in it and one fork child that finished: its result (job `job_id`)
/// was observed and never delivered, as if the process had died right after
/// the child's turn. The fixture and the forker's session.
pub(super) async fn a_default_mob_fork_result_never_delivered(
    launch: &meerkat_mob::MobId,
    job_id: &str,
) -> (CouncilFixture, meerkat_core::SessionId) {
    let fixture = {
        let launch = launch.clone();
        CouncilFixture::new_with(
            |_| ScriptedTurn::Text(CHILD_REPLY.to_string()),
            move |state, state_root| declare_launch(state, state_root, &launch),
        )
    };
    fixture
        .state
        .serve_default_mob(support::council_definition(launch.as_str()))
        .await
        .expect("the launch creates its default mob");
    fixture
        .state
        .mob_spawn(
            launch,
            ProfileName::from("participant"),
            AgentIdentity::from("forker"),
            Some(meerkat_mob::MobRuntimeMode::TurnDriven),
            Some(meerkat_mob::MobBackendKind::Session),
            None,
        )
        .await
        .expect("spawn the forker");
    let handle = fixture
        .state
        .handle_for(launch)
        .await
        .expect("the default mob");
    let owner = handle
        .resolve_bridge_session_id(&AgentIdentity::from("forker"))
        .await
        .expect("the forker's session");
    let (_fork, run) = handle
        .fork_member_then_run_detached(
            &AgentIdentity::from("forker"),
            child_spec("relink-child"),
            None,
            "fork_off_result",
            16 * 1024,
            meerkat_core::DurableForkSourceAdmission::Quiescent,
            None,
            Some(ForkJobBinding {
                job_id: job_id.to_string(),
                owner_session_id: owner.clone(),
                retained_work: None,
            }),
        )
        .await
        .expect("fork");
    // No custodian: the outcome is observed here and never delivered.
    assert!(matches!(
        run.outcome().await,
        Some(ForkChildRunOutcome::Completed(_))
    ));
    assert_eq!(completion_records(&fixture, &owner, job_id).await, 0);
    (fixture, owner)
}
