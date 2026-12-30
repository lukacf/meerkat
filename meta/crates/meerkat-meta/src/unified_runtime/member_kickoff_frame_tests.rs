//! The kickoff frames of a mob the host serves beside its launch mob.
//!
//! Such a mob has a reader of its own journal, made with its entry, and
//! Console events of its own. The records of its members' kickoffs are
//! frames of the host's Console log under that mob. A mob that was
//! destroyed and created again under its id is another incarnation whose
//! journal counts from one again: its records stand at the places the
//! earlier mob's stood at, and they are frames of their own, named by the
//! incarnation.
//!
//! The fixture is the one of the entries' rows: a launch that declares its
//! mob to its mob set, whose set builds a second mob of the host.

#![allow(clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use meerkat_mob::event::{MobEvent, MobEventKind};
use meerkat_mob::{AgentIdentity, MobHandle, MobId, MobMemberKickoffPhase, SpawnMemberSpec};

use super::UnifiedRuntime;
use super::member_kickoff_frame::MEMBER_KICKOFF_EVENT_TYPE;
use super::mob_entries_tests::{definition, launch, second_mob, set_of, shut_down};
use crate::console_aggregator::{
    ConsoleFrame, ConsoleTimelineWindowQuery, HideImplicitDelegateMembersConsoleVisibilityPolicy,
};

/// A launch whose console projection is built, and whose requests resolve
/// the mobs its mob set builds for the host.
async fn console_host(temp: &tempfile::TempDir) -> UnifiedRuntime {
    let (host, _sessions) = launch(temp, definition("host")).await;
    host.initialize_console_projection_with_policy(Arc::new(
        HideImplicitDelegateMembersConsoleVisibilityPolicy,
    ))
    .expect("the runtime's console projection");
    host
}

/// The kickoff records the journal of `handle`'s mob holds, read now and
/// again every 25 ms until one of them ends a kickoff (`started`, `failed`
/// or `cancelled`), for at most a minute.
async fn kickoff_records_to_the_end(handle: &MobHandle) -> Vec<MobEvent> {
    let give_up = tokio::time::Instant::now() + Duration::from_mins(1);
    loop {
        let records: Vec<MobEvent> = handle
            .poll_events(0, 512)
            .await
            .expect("the journal is read")
            .into_iter()
            .filter(|event| matches!(event.kind, MobEventKind::MemberKickoffUpdated { .. }))
            .collect();
        let ended = records.iter().any(|event| {
            matches!(
                &event.kind,
                MobEventKind::MemberKickoffUpdated { kickoff, .. } if matches!(
                    kickoff.phase,
                    MobMemberKickoffPhase::Started
                        | MobMemberKickoffPhase::Failed
                        | MobMemberKickoffPhase::Cancelled
                )
            )
        });
        if ended {
            return records;
        }
        assert!(
            tokio::time::Instant::now() < give_up,
            "the kickoff reached no end; its records: {records:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The kickoff frames the host's Console log holds under `mob`, in the
/// order of their records' places: read now and again every 25 ms until
/// each id of `awaited` is among them, for at most ten seconds.
async fn kickoff_frames_of(
    host: &UnifiedRuntime,
    mob: &MobId,
    awaited: &[String],
) -> Vec<ConsoleFrame> {
    let give_up = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut frames: Vec<ConsoleFrame> = host
            .console_log_store()
            .query_windowed_frames_of_mob(ConsoleTimelineWindowQuery {
                mob_id: Some(mob.clone()),
                ..Default::default()
            })
            .await
            .expect("the read of one mob")
            .frames
            .into_iter()
            .filter(|frame| frame.kind == MEMBER_KICKOFF_EVENT_TYPE)
            .collect();
        let all_there = awaited
            .iter()
            .all(|id| frames.iter().any(|frame| &frame.id == id));
        if all_there || tokio::time::Instant::now() >= give_up {
            frames.sort_by_key(|frame| frame.payload["mob_event_cursor"].as_u64());
            return frames;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A member of a mob the host serves beside its launch mob is given a first
/// message: each record of its kickoff is a frame of the host's Console
/// log, under that mob, with the witness of that mob's own member. The mob
/// is then destroyed and a mob created again under its id, with a member of
/// the same name that is given a first message too. The second mob's
/// records stand at places the first mob's stood at, and each of them is a
/// frame of its own, named by the second mob's incarnation.
#[tokio::test]
async fn a_hosted_mob_and_the_mob_created_again_under_its_id_have_their_own_kickoff_frames() {
    const MEMBER: &str = "desk";
    let temp = tempfile::tempdir().expect("tempdir");
    let host = console_host(&temp).await;
    let second_definition = definition("second");

    let mut incarnations = Vec::new();
    let mut places: Vec<BTreeSet<u64>> = Vec::new();
    let mut frame_ids: Vec<Vec<String>> = Vec::new();
    let mut second_id = None;
    for life in ["the first mob", "the mob created again"] {
        let id = second_mob(&host, second_definition.clone()).await;
        if let Some(earlier) = second_id.as_ref() {
            assert_eq!(&id, earlier, "{life} has the id of the mob before it");
        }
        let handle = set_of(&host)
            .handle_for(&id)
            .await
            .expect("the set serves the mob");
        {
            let mob = host
                .resolve_mob(Some(&id))
                .await
                .expect("the mob of the host resolves");
            Box::pin(mob.spawn(SpawnMemberSpec::from_wire(
                "worker".to_string(),
                MEMBER.to_string(),
                Some("Report what you find.".to_string().into()),
                None,
                None,
            )))
            .await
            .expect("the member spawns");
        }
        let records = kickoff_records_to_the_end(&handle).await;
        let expected: Vec<String> = records
            .iter()
            .map(|event| {
                format!(
                    "member-kickoff:{id}:{}:{}",
                    handle.incarnation(),
                    event.cursor
                )
            })
            .collect();
        let session = handle
            .resolve_bridge_session_id(&AgentIdentity::from(MEMBER))
            .await
            .expect("the member has a session")
            .to_string();

        let frames = kickoff_frames_of(&host, &id, &expected).await;
        let of_this_mob: Vec<&ConsoleFrame> = frames
            .iter()
            .filter(|frame| expected.contains(&frame.id))
            .collect();
        assert_eq!(
            of_this_mob
                .iter()
                .map(|frame| frame.id.clone())
                .collect::<Vec<_>>(),
            expected,
            "{life}: the log holds, under the mob, one frame for each record of its member's \
             kickoff, named by the mob's incarnation"
        );
        for frame in of_this_mob {
            assert_eq!(frame.mob_id.as_ref(), Some(&id), "{life}: {}", frame.id);
            // A pending record is read as the mob admits the spawn, which is
            // before the member is on the roster unless the reader comes to
            // it late: its frame names the member's session or none. Every
            // later record of the kickoff names it.
            if frame.payload["phase"].as_str() == Some("pending") && frame.session_id.is_none() {
                assert!(
                    frame.source.member_provenance.is_none(),
                    "{life}: {} names no session and is stored with no witness",
                    frame.id
                );
                continue;
            }
            assert_eq!(
                frame.session_id.as_deref(),
                Some(session.as_str()),
                "{life}: {} names the member's session",
                frame.id
            );
            let witness = frame.source.member_provenance.as_ref().unwrap_or_else(|| {
                panic!("{life}: {} is stored with its member's witness", frame.id)
            });
            assert_eq!(
                (
                    witness.primary_mob_id.as_str(),
                    witness.identity.session_id.as_deref()
                ),
                (id.as_str(), Some(session.as_str())),
                "{life}: {} is witnessed by the member of its own mob",
                frame.id
            );
        }

        incarnations.push(handle.incarnation());
        places.push(records.iter().map(|event| event.cursor).collect());
        frame_ids.push(expected);
        if second_id.is_none() {
            let destroyed = Box::pin(set_of(&host).mob_destroy(&id)).await;
            assert!(
                destroyed.is_ok(),
                "the set destroys the mob: {:?}",
                destroyed.as_ref().err()
            );
            second_id = Some(id);
        }
    }

    assert_ne!(
        incarnations[0], incarnations[1],
        "control: the two mobs of one id are two incarnations"
    );
    assert!(
        places[0].intersection(&places[1]).next().is_some(),
        "control: the second mob's records stand at places the first mob's stood at: {places:?}"
    );
    assert!(
        frame_ids[0].iter().all(|id| !frame_ids[1].contains(id)),
        "no frame of the first mob stands in for one of the second's: {frame_ids:?}"
    );

    let second_id = second_id.expect("the mob was created");
    shut_down(&host, &[&second_id]).await;
}
