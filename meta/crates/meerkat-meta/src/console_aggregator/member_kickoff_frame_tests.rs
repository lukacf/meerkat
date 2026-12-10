//! The Console frame of a member's own kickoff record.
//!
//! A spawn that gives a member a first message starts that member's kickoff,
//! and the member's mob records each phase of it in its journal. Each such
//! record is a frame of the Console log under the member's own name, so what
//! a Console shows of a kickoff (that it started, that it failed and why)
//! does not depend on a wired peer having been told of it.
//!
//! The rows run a launch over an in-memory mob, with the test model client,
//! and read the Console log the launch's own events are projected into.

#![allow(clippy::expect_used, clippy::panic)]

use meerkat_mob::SpawnMemberSpec;

use super::tests::build_stress_runtime_as;
use super::*;
use crate::mob_composition_manifest::CompositionAuthority;

/// The frame kind of a member's kickoff record: the name its journal event
/// has on the structural event surface.
const KIND: &str = "member_kickoff_updated";

/// The namespace the rows register their launch under.
const NAMESPACE: &str = "test";

/// How long a row waits for a kickoff to reach its end in the journal.
const KICKOFF_ENDS_WITHIN: Duration = Duration::from_mins(1);

/// How long a row waits for the frames of records the journal already holds.
const FRAMES_WITHIN: Duration = Duration::from_secs(10);

/// One kickoff record of a member, as the launch's reader of its mob's
/// journal was shown it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    /// The record's place in the journal.
    cursor: u64,
    phase: String,
    /// When the mob wrote the record, in milliseconds.
    updated_at_ms: u64,
}

/// The kickoff records of `member` that the launch's journal reader is shown
/// through `shown`, up to the first one that ends the kickoff (`started`,
/// `failed` or `cancelled`). What was shown until then when no such record
/// comes within [`KICKOFF_ENDS_WITHIN`].
async fn records_to_the_kickoffs_end(
    shown: &mut broadcast::Receiver<crate::types::MobStructuralEventEnvelope>,
    member: &str,
) -> Result<Vec<Record>, Vec<Record>> {
    let mut records = Vec::new();
    let ended = tokio::time::timeout(KICKOFF_ENDS_WITHIN, async {
        loop {
            let envelope = match shown.recv().await {
                Ok(envelope) => envelope,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break false,
            };
            if envelope.kind != KIND || envelope.agent_identity.as_deref() != Some(member) {
                continue;
            }
            let kickoff = &envelope.data["kickoff"];
            let phase = kickoff["phase"]
                .as_str()
                .expect("a kickoff record names its phase")
                .to_string();
            let written = &kickoff["updated_at"];
            let updated_at_ms = written["secs_since_epoch"]
                .as_u64()
                .expect("a kickoff record says when it was written")
                * 1_000
                + written["nanos_since_epoch"]
                    .as_u64()
                    .expect("a kickoff record says when it was written")
                    / 1_000_000;
            let ends = matches!(phase.as_str(), "started" | "failed" | "cancelled");
            records.push(Record {
                cursor: envelope.cursor,
                phase,
                updated_at_ms,
            });
            if ends {
                break true;
            }
        }
    })
    .await
    .unwrap_or(false);
    if ended { Ok(records) } else { Err(records) }
}

/// The frames of the kickoff record kind the log holds under `identity`, in
/// the order of the records' places in the journal: read now and again every
/// 25 ms until it holds `count` of them, for at most [`FRAMES_WITHIN`].
async fn kickoff_frames(
    aggregator: &MetaConsoleAggregator,
    identity: &str,
    count: usize,
) -> Vec<ConsoleFrame> {
    let give_up = tokio::time::Instant::now() + FRAMES_WITHIN;
    loop {
        let mut frames: Vec<ConsoleFrame> = aggregator
            .store()
            .query_frames(ConsoleTimelineQuery {
                identity: Some(identity.to_string()),
                limit: 500,
                ..Default::default()
            })
            .await
            .expect("the member's frames")
            .frames
            .into_iter()
            .filter(|frame| frame.kind == KIND)
            .collect();
        if frames.len() >= count || tokio::time::Instant::now() >= give_up {
            frames.sort_by_key(|frame| frame.payload["mob_event_cursor"].as_u64());
            return frames;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A member that is wired to nobody is given a first message. Nobody is told
/// of its kickoff, and the Console log holds the kickoff all the same: one
/// frame for each record the mob wrote, under the member's own name, named
/// by the record's place in the journal, with the record's phase and time.
/// Each frame names the session of the member the record is of, so it is
/// stored with that member's witness and read by whoever may view the
/// member.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_wired_to_nobody_has_a_frame_for_each_record_of_its_kickoff() {
    const MEMBER: &str = "kickoff-alone";
    let (_temp, runtime, _service) =
        build_stress_runtime_as(0, Duration::ZERO, None, CompositionAuthority::Authoritative).await;
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime_handles_with_policy(
        "kickoff-frames",
        NAMESPACE,
        runtime.mob_runtime().clone(),
        None,
        runtime.console_events(),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let mut shown = runtime.subscribe_mob_events();

    runtime
        .spawn(SpawnMemberSpec::from_wire(
            "worker".to_string(),
            MEMBER.to_string(),
            Some("Report what you find.".to_string().into()),
            None,
            None,
        ))
        .await
        .expect("the member spawns");
    let records = records_to_the_kickoffs_end(&mut shown, MEMBER)
        .await
        .unwrap_or_else(|until_then| {
            panic!("the member's kickoff reached no end; its records until then: {until_then:?}")
        });
    assert!(
        records.len() >= 2,
        "control: the journal holds the kickoff phase by phase: {records:?}"
    );

    let handle = runtime.mob_handle();
    let member_id = crate::member_comms_id::mob_member_id(MEMBER);
    let seat = handle
        .get_member(&member_id)
        .await
        .expect("the roster is read")
        .expect("the member is on the roster");
    assert!(
        seat.wired_to.is_empty(),
        "control: the member is wired to nobody: {:?}",
        seat.wired_to
    );
    let session = seat
        .bridge_session_id()
        .expect("the member has a session")
        .to_string();
    let mob_id = handle.mob_id().to_string();

    let identity = format!("{NAMESPACE}/{MEMBER}");
    let frames = kickoff_frames(&aggregator, &identity, records.len()).await;
    assert_eq!(
        frames
            .iter()
            .map(|frame| frame.id.clone())
            .collect::<Vec<_>>(),
        records
            .iter()
            .map(|record| format!("member-kickoff:{mob_id}:{}", record.cursor))
            .collect::<Vec<_>>(),
        "the log holds one frame for each record of the member's kickoff, named by the \
         record's place in the journal (the records: {records:?})"
    );
    for (frame, record) in frames.iter().zip(&records) {
        assert_eq!(frame.identity, identity, "{record:?}");
        assert_eq!(
            frame.source.kind,
            ConsoleFrameSourceKind::ConsoleEvent,
            "{record:?}"
        );
        assert_eq!(frame.payload["phase"], json!(record.phase), "{record:?}");
        assert_eq!(
            frame.payload["mob_event_cursor"],
            json!(record.cursor),
            "{record:?}"
        );
        assert_eq!(
            frame.timestamp_ms, record.updated_at_ms,
            "the frame's time is the record's: {record:?}"
        );
        assert_eq!(
            frame.payload["updated_at_ms"],
            json!(record.updated_at_ms),
            "{record:?}"
        );
        assert_eq!(frame.payload["role"], json!("worker"), "{record:?}");
        assert_eq!(
            frame.payload.get("error"),
            None,
            "a record with no error names none: {record:?}"
        );
        assert_eq!(
            frame.session_id.as_deref(),
            Some(session.as_str()),
            "the frame names the session of the member the record is of: {record:?}"
        );
        let witness =
            frame.source.member_provenance.as_ref().unwrap_or_else(|| {
                panic!("the frame is stored with its member's witness: {record:?}")
            });
        assert_eq!(
            witness.identity.session_id.as_deref(),
            Some(session.as_str()),
            "{record:?}"
        );
        assert_eq!(witness.member.role, "worker", "{record:?}");
    }

    let _ = handle.stop().await;
}
