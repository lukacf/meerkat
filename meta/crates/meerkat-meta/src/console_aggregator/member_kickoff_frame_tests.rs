//! The Console frame of a member's own kickoff record.
//!
//! A mob runs a kickoff for a fresh member of the default runtime mode at
//! every spawn, with or without a first message, and records each phase of
//! it in its journal. Each such record is a frame of the Console log under
//! the member's own name, so what a Console shows of a kickoff (that it
//! started, that it failed and why) does not depend on a wired peer having
//! been told of it.
//!
//! The rows run a launch over an in-memory mob, with the test model client,
//! and read the Console log the launch's own events are projected into. The
//! rows of the reader's start run a second reader of the launch's journal,
//! with Console events, a projection and a stored place of its own.

#![allow(clippy::expect_used, clippy::panic)]

use meerkat_mob::event::{MobEvent, MobEventKind};
use meerkat_mob::{KickoffNotices, MemberLifecycleSettlement, SpawnMemberSpec};

use super::tests::build_stress_runtime_as;
use super::*;
use crate::access::{AccessControlConfig, AccessController, AccessEffect, AccessRule};
use crate::mob_composition_manifest::CompositionAuthority;
use crate::runtime::{InMemoryMetadataStore, PersistentMetadataStore};
use crate::unified_runtime::member_kickoff_frame::{
    KICKOFF_TAIL_EVENTS, KickoffRecords, ROSTER_READS, record_member_kickoff,
};
use crate::unified_runtime::mob_events::MobEventsStore;

/// The frame kind of a member's kickoff record: the name its journal event
/// has on the structural event surface.
const KIND: &str = "member_kickoff_updated";

/// The key and the namespace the rows register their launch under.
const RUNTIME_KEY: &str = "kickoff-frames";
const NAMESPACE: &str = "test";

/// The kind of the frame a row appends to learn that the projection of the
/// events before it is done.
const MARKER_KIND: &str = "kickoff_rows_marker";

/// How long a row waits for a kickoff to reach its end in the journal, and
/// for a reader to show an event the journal holds.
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

/// The frames of `kind` the log holds under `identity`: read now and again
/// every 25 ms until it holds `count` of them, for at most
/// [`FRAMES_WITHIN`].
async fn frames_of_kind(
    aggregator: &MetaConsoleAggregator,
    identity: &str,
    kind: &str,
    count: usize,
) -> Vec<ConsoleFrame> {
    let give_up = tokio::time::Instant::now() + FRAMES_WITHIN;
    loop {
        let frames: Vec<ConsoleFrame> = aggregator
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
            .filter(|frame| frame.kind == kind)
            .collect();
        if frames.len() >= count || tokio::time::Instant::now() >= give_up {
            return frames;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The frames of the kickoff record kind the log holds under `identity`, in
/// the order of the records' places in the journal, once it holds `count`
/// of them ([`frames_of_kind`]).
async fn kickoff_frames(
    aggregator: &MetaConsoleAggregator,
    identity: &str,
    count: usize,
) -> Vec<ConsoleFrame> {
    let mut frames = frames_of_kind(aggregator, identity, KIND, count).await;
    frames.sort_by_key(|frame| frame.payload["mob_event_cursor"].as_u64());
    frames
}

fn ids(frames: &[ConsoleFrame]) -> Vec<String> {
    frames.iter().map(|frame| frame.id.clone()).collect()
}

/// The phases of `records`, in the journal's order.
fn phases_of(records: &[Record]) -> Vec<&str> {
    records.iter().map(|record| record.phase.as_str()).collect()
}

/// The frame `id` the log holds under `identity`: read now and again every
/// 25 ms for at most [`FRAMES_WITHIN`].
async fn frame_with_id(
    aggregator: &MetaConsoleAggregator,
    identity: &str,
    id: &str,
) -> ConsoleFrame {
    let give_up = tokio::time::Instant::now() + FRAMES_WITHIN;
    loop {
        let found = aggregator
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
            .find(|frame| frame.id == id);
        match found {
            Some(frame) => return frame,
            None if tokio::time::Instant::now() >= give_up => {
                panic!("the log holds no frame {id} under {identity}")
            }
            None => tokio::time::sleep(Duration::from_millis(25)).await,
        }
    }
}

/// The id of the frame of the record at `cursor` of `handle`'s mob.
fn frame_id(handle: &MobHandle, cursor: u64) -> String {
    format!(
        "member-kickoff:{}:{}:{cursor}",
        handle.mob_id(),
        handle.incarnation()
    )
}

/// The whole journal of `handle`'s mob.
async fn journal(handle: &MobHandle) -> Vec<MobEvent> {
    let mut events: Vec<MobEvent> = Vec::new();
    loop {
        let after = events.last().map_or(0, |event| event.cursor);
        let page = handle
            .poll_events(after, 512)
            .await
            .expect("the journal is read");
        if page.is_empty() {
            return events;
        }
        events.extend(page);
    }
}

/// The place of the last event `journal` holds.
fn end_of(journal: &[MobEvent]) -> u64 {
    journal.last().expect("the journal holds events").cursor
}

/// The kickoff records `journal` holds, of every member.
fn kickoff_events(journal: &[MobEvent]) -> Vec<MobEvent> {
    journal
        .iter()
        .filter(|event| matches!(event.kind, MobEventKind::MemberKickoffUpdated { .. }))
        .cloned()
        .collect()
}

/// The kickoff records `journal` holds of `member`.
fn kickoff_events_of(journal: &[MobEvent], member: &str) -> Vec<MobEvent> {
    let member = crate::member_comms_id::mob_member_id(member);
    journal
        .iter()
        .filter(|event| {
            matches!(
                &event.kind,
                MobEventKind::MemberKickoffUpdated { member: of, .. } if *of == member
            )
        })
        .cloned()
        .collect()
}

/// A kickoff record the journal does not hold: `event`, a record it does
/// hold, placed at `cursor` with `change` made to it in the form the journal
/// stores (`member`, and under `kickoff` the `phase`, `error` and
/// `objective_id`).
fn record_like(event: &MobEvent, cursor: u64, change: impl FnOnce(&mut Value)) -> MobEvent {
    let mut kind = serde_json::to_value(&event.kind).expect("a journal event's kind serializes");
    change(&mut kind);
    MobEvent {
        cursor,
        kind: serde_json::from_value(kind).expect("the changed record is a kickoff record"),
        ..event.clone()
    }
}

/// A launch that speaks for its composition, with a mob of no members, and
/// the Console log its events are projected into.
struct Launch {
    _temp: tempfile::TempDir,
    runtime: Arc<UnifiedRuntime>,
    aggregator: MetaConsoleAggregator,
    /// The service the launch's mob creates its members' sessions in.
    sessions: super::tests::DelayedHistorySessionService,
}

impl Launch {
    async fn start() -> Self {
        let (temp, runtime, sessions) =
            build_stress_runtime_as(0, Duration::ZERO, None, CompositionAuthority::Authoritative)
                .await;
        let aggregator = MetaConsoleAggregator::in_memory();
        register(&aggregator, &runtime, runtime.console_events());
        Self {
            _temp: temp,
            runtime,
            aggregator,
            sessions,
        }
    }

    /// Spawn `member` with a first message and `labels`, and wait for its
    /// kickoff to end: the records the launch's reader was shown of it.
    async fn kicked_off(&self, member: &str, labels: &[(&str, &str)]) -> Vec<Record> {
        self.kicked_off_telling(member, labels, None).await
    }

    /// [`Self::kicked_off`] for a spawn that states whether the member's
    /// kickoff tells its wired peers. `None` states nothing, as a spawn of
    /// any release before the option did.
    async fn kicked_off_telling(
        &self,
        member: &str,
        labels: &[(&str, &str)],
        notices: Option<KickoffNotices>,
    ) -> Vec<Record> {
        let mut shown = self.runtime.subscribe_mob_events();
        let mut spec = SpawnMemberSpec::from_wire(
            "worker".to_string(),
            member.to_string(),
            Some("Report what you find.".to_string().into()),
            None,
            None,
        );
        if let Some(notices) = notices {
            spec = spec.with_kickoff_notices(notices);
        }
        if !labels.is_empty() {
            spec.labels = Some(
                labels
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect(),
            );
        }
        self.runtime.spawn(spec).await.expect("the member spawns");
        records_to_the_kickoffs_end(&mut shown, member)
            .await
            .unwrap_or_else(|until_then| {
                panic!(
                    "the kickoff of {member} reached no end; its records until then: \
                     {until_then:?}"
                )
            })
    }

    /// Spawn `member` with no first message, for the events its spawn gives
    /// the journal. The member has a kickoff of its own, which is not waited
    /// for: its records come after the place a row that seats a member reads
    /// the journal up to.
    async fn seated(&self, member: &str) {
        self.runtime
            .spawn(SpawnMemberSpec::from_wire(
                "worker".to_string(),
                member.to_string(),
                None,
                None,
                None,
            ))
            .await
            .expect("a member with no first message spawns");
    }

    async fn stop(self) {
        let _ = self.runtime.mob_handle().stop().await;
    }
}

/// Register `runtime`'s mob with `aggregator`, its Console events being
/// `console_events`: each of them is from here on a frame of the log.
fn register(
    aggregator: &MetaConsoleAggregator,
    runtime: &UnifiedRuntime,
    console_events: ConsoleEventStore,
) {
    aggregator.register_runtime_handles_with_policy(
        RUNTIME_KEY,
        NAMESPACE,
        runtime.mob_runtime().clone(),
        None,
        console_events,
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
}

/// A member that is wired to nobody is given a first message. Nobody is told
/// of its kickoff, and the Console log holds the kickoff all the same: one
/// frame for each record the mob wrote, under the member's own name, named
/// by the mob, its incarnation and the record's place in the journal, with
/// the record's phase and time. The frame of a record that was read once the
/// member was on the roster names the member's session, so it is stored with
/// that member's witness and read by whoever may view the member: that is
/// every record after the pending one, and the pending one where the reader
/// came to it late. A pending record that is read as the mob admits the
/// spawn names no session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_wired_to_nobody_has_a_frame_for_each_record_of_its_kickoff() {
    const MEMBER: &str = "kickoff-alone";
    let launch = Launch::start().await;
    let records = launch.kicked_off(MEMBER, &[]).await;
    assert!(
        records.len() >= 2,
        "control: the journal holds the kickoff phase by phase: {records:?}"
    );

    let handle = launch.runtime.mob_handle();
    let seat = handle
        .get_member(&crate::member_comms_id::mob_member_id(MEMBER))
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

    let identity = format!("{NAMESPACE}/{MEMBER}");
    let frames = kickoff_frames(&launch.aggregator, &identity, records.len()).await;
    assert_eq!(
        ids(&frames),
        records
            .iter()
            .map(|record| frame_id(&handle, record.cursor))
            .collect::<Vec<_>>(),
        "the log holds one frame for each record of the member's kickoff, named by the mob, \
         its incarnation and the record's place in the journal (the records: {records:?})"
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
        // What a Console of the release before reads to call a frame it has
        // no words for a failure is in no payload, and no other key is. A
        // record with no error names none.
        let keys: BTreeSet<&str> = frame
            .payload
            .as_object()
            .expect("the payload is an object")
            .keys()
            .map(String::as_str)
            .collect();
        // The pending record is shown to the reader as the mob admits the
        // spawn, which is before the member is on the roster unless the
        // reader comes to it late: its frame carries the member's seat or
        // nothing of it. Every later record is written once the member is
        // seated, and its frame carries the seat.
        if record.phase == "pending" && frame.session_id.is_none() {
            assert_eq!(
                keys,
                BTreeSet::from(["phase", "objective_id", "updated_at_ms", "mob_event_cursor"]),
                "{record:?}"
            );
            assert!(
                frame.source.member_provenance.is_none(),
                "a frame that names no session is stored with no witness: {record:?}"
            );
            continue;
        }
        assert_eq!(frame.payload["role"], json!("worker"), "{record:?}");
        assert_eq!(
            keys,
            BTreeSet::from([
                "phase",
                "objective_id",
                "updated_at_ms",
                "mob_event_cursor",
                "role",
                "session_id",
            ]),
            "{record:?}"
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
    assert!(
        records.iter().any(|record| record.phase != "pending"),
        "control: the kickoff has a record after its pending one, whose frame carries the seat: \
         {records:?}"
    );

    launch.stop().await;
}

/// A spawn can state that its member's kickoff tells no wired peer
/// (`kickoff_notices: off`). The Console's kickoff frames do not come from
/// those notices: they come from the mob's own record of the kickoff, which
/// the mob keeps for such a member as for any other. So a member spawned with
/// the option has a frame for each record of its kickoff, with the phases a
/// member spawned without it has, and the mob holds the choice it was spawned
/// with.
///
/// No peer is wired here. What the option does to the notices has its rows
/// in the mob crate; this row holds the other half, that the Console's
/// frames do not depend on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_kickoff_tells_no_peer_has_a_frame_for_each_record_of_its_kickoff() {
    const QUIET: &str = "kickoff-tells-no-peer";
    const TOLD: &str = "kickoff-tells-its-peers";
    let launch = Launch::start().await;
    let quiet = launch
        .kicked_off_telling(QUIET, &[], Some(KickoffNotices::Off))
        .await;
    let told = launch
        .kicked_off_telling(TOLD, &[], Some(KickoffNotices::WiredPeers))
        .await;

    let handle = launch.runtime.mob_handle();
    assert_eq!(
        handle
            .member_kickoff_notices(&crate::member_comms_id::mob_member_id(QUIET))
            .await,
        KickoffNotices::Off,
        "control: the mob holds the choice the member was spawned with"
    );
    assert_eq!(
        handle
            .member_kickoff_notices(&crate::member_comms_id::mob_member_id(TOLD))
            .await,
        KickoffNotices::WiredPeers,
        "control: the mob holds the choice the member was spawned with"
    );
    assert!(
        quiet.len() >= 2,
        "control: the journal holds the kickoff of a member that tells no peer phase by phase: \
         {quiet:?}"
    );
    assert_eq!(
        phases_of(&quiet),
        phases_of(&told),
        "the mob records the kickoff of a member that tells no peer as it records one that tells \
         its peers"
    );

    for (member, records) in [(QUIET, &quiet), (TOLD, &told)] {
        let identity = format!("{NAMESPACE}/{member}");
        let frames = kickoff_frames(&launch.aggregator, &identity, records.len()).await;
        assert_eq!(
            ids(&frames),
            records
                .iter()
                .map(|record| frame_id(&handle, record.cursor))
                .collect::<Vec<_>>(),
            "the log holds one frame for each record of {member}'s kickoff (the records: \
             {records:?})"
        );
        for (frame, record) in frames.iter().zip(records.iter()) {
            assert_eq!(frame.identity, identity, "{record:?}");
            assert_eq!(frame.payload["phase"], json!(record.phase), "{record:?}");
        }
    }

    launch.stop().await;
}

/// The reader of a journal can be shown a record again: it stores its place
/// after it has done with an event, so a stop in between shows it the event
/// once more at the next start. The record is one frame all the same. In one
/// process the mob's Console events hold the record's event and append none
/// under its id. After a restart they hold nothing, the event is appended
/// again, and the log, which outlives the process, holds its frame already.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_the_reader_is_shown_again_is_one_frame() {
    const MEMBER: &str = "kickoff-again";
    let launch = Launch::start().await;
    let records = launch.kicked_off(MEMBER, &[]).await;
    let identity = format!("{NAMESPACE}/{MEMBER}");
    let before = kickoff_frames(&launch.aggregator, &identity, records.len()).await;
    assert_eq!(
        before.len(),
        records.len(),
        "control: the log holds the kickoff's frames: {records:?}"
    );
    let handle = launch.runtime.mob_handle();
    let last = kickoff_events_of(&journal(&handle).await, MEMBER)
        .pop()
        .expect("the journal holds the member's kickoff");

    assert!(
        !record_member_kickoff(&handle, &launch.runtime.console_events(), &last).await,
        "the Console events hold the record's event and append no second one"
    );

    let after_restart = ConsoleEventStore::new();
    after_restart.bind_launch_mob(handle.mob_id());
    register(&launch.aggregator, &launch.runtime, after_restart.clone());
    assert!(
        record_member_kickoff(&handle, &after_restart, &last).await,
        "control: Console events that do not hold the record's event append it"
    );
    // An event appended after the record's is projected after it: once its
    // frame is in the log, the record's projection is done.
    after_restart
        .append(MEMBER, None, MARKER_KIND, json!({}))
        .await;
    assert_eq!(
        frames_of_kind(&launch.aggregator, &identity, MARKER_KIND, 1)
            .await
            .len(),
        1,
        "control: the events appended after the restart are projected"
    );
    assert_eq!(
        ids(&kickoff_frames(&launch.aggregator, &identity, records.len()).await),
        ids(&before),
        "the record shown again wrote no second frame"
    );

    launch.stop().await;
}

/// A reader of a mob's journal as a launch runs one, beside the launch's
/// own: with Console events its kickoff records are written into, a
/// projection it shows its events, and a store of its place in the journal.
struct Reader {
    console_events: ConsoleEventStore,
    shown: broadcast::Receiver<crate::types::MobStructuralEventEnvelope>,
    places: Arc<dyn PersistentMetadataStore>,
    mob_id: String,
    task: tokio::task::JoinHandle<()>,
}

impl Reader {
    /// Start a reader of `handle`'s journal that writes its kickoff records
    /// into `console_events`. `place` is the place stored for it before it
    /// starts (none: it has no place of its own), `tail` how far back a
    /// reader with no place looks, and `speaks` whether its launch speaks
    /// for its composition.
    async fn start(
        handle: &MobHandle,
        console_events: ConsoleEventStore,
        place: Option<u64>,
        tail: u64,
        speaks: bool,
    ) -> Self {
        let mob_id = handle.mob_id().to_string();
        let places: Arc<dyn PersistentMetadataStore> = Arc::new(InMemoryMetadataStore::new());
        if let Some(place) = place {
            places
                .set_subscription_cursor(&mob_id, place)
                .await
                .expect("the place is stored");
        }
        let projection = MobEventsStore::new();
        let shown = projection.subscribe();
        let task = tokio::spawn(
            crate::unified_runtime::run_mob_events_subscription_with_kickoff_records(
                handle.clone(),
                projection,
                Arc::clone(&places),
                speaks,
                KickoffRecords::with_tail(console_events.clone(), tail),
            ),
        );
        Self {
            console_events,
            shown,
            places,
            mob_id,
            task,
        }
    }

    /// Console events of `handle`'s mob that hold nothing yet.
    fn console_events_of(handle: &MobHandle) -> ConsoleEventStore {
        let console_events = ConsoleEventStore::new();
        console_events.bind_launch_mob(handle.mob_id());
        console_events
    }

    /// The places of the events the reader shows its projection from now
    /// on, up to and with the first one past `place`. The reader takes its
    /// events one at a time, so by then it has done all it does with every
    /// event up to `place`.
    async fn shown_until_past(&mut self, place: u64) -> Vec<u64> {
        let mut places = Vec::new();
        let past = self
            .shown_past_within(place, KICKOFF_ENDS_WITHIN, &mut places)
            .await;
        assert!(
            past,
            "control: the reader shows its projection an event past {place}; it showed {places:?}"
        );
        places
    }

    /// [`Self::shown_until_past`] for at most `within`: the places shown are
    /// added to `places`, and the answer is whether one past `place` is
    /// among them.
    async fn shown_past_within(
        &mut self,
        place: u64,
        within: Duration,
        places: &mut Vec<u64>,
    ) -> bool {
        tokio::time::timeout(within, async {
            loop {
                match self.shown.recv().await {
                    Ok(envelope) => {
                        places.push(envelope.cursor);
                        if envelope.cursor > place {
                            break true;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break false,
                }
            }
        })
        .await
        .unwrap_or(false)
    }

    /// The kickoff records the reader's Console events hold, in the order
    /// they were written: each record's place in the journal and its
    /// event's id.
    async fn written(&self) -> Vec<(u64, String)> {
        self.console_events
            .replay_all(None)
            .await
            .expect("the Console events are read")
            .into_iter()
            .filter(|envelope| envelope.event_type == KIND)
            .map(|envelope| {
                (
                    envelope.data["mob_event_cursor"]
                        .as_u64()
                        .expect("a kickoff record's event names its place"),
                    envelope.event_id,
                )
            })
            .collect()
    }

    /// [`Self::written`], read now and again every 25 ms until it holds the
    /// record whose event has the id `awaited`, for at most
    /// [`FRAMES_WITHIN`]. A reader writes its records in the order of their
    /// places, so by then it has written every record before that one.
    async fn written_once_it_holds(&self, awaited: &str) -> Vec<(u64, String)> {
        let give_up = tokio::time::Instant::now() + FRAMES_WITHIN;
        loop {
            let written = self.written().await;
            if written.iter().any(|(_, id)| id == awaited) || tokio::time::Instant::now() >= give_up
            {
                return written;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// The place stored for the reader now.
    async fn place(&self) -> Option<u64> {
        self.places
            .get_subscription_cursor(&self.mob_id)
            .await
            .expect("the place is read")
    }

    /// End the reader.
    async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

/// The places and ids of the frames of the kickoff records among `events`.
fn frames_of(handle: &MobHandle, events: &[MobEvent]) -> Vec<(u64, String)> {
    kickoff_events(events)
        .iter()
        .map(|event| (event.cursor, frame_id(handle, event.cursor)))
        .collect()
}

/// The Console log is the authoritative launch's. The reader of a launch
/// that does not speak for its composition (a candidate) is shown the mob's
/// journal and writes no kickoff record into the mob's Console events; the
/// reader of the launch that speaks writes one for each record.
///
/// A candidate's reader is run here from each place a reader can begin at: a
/// stored place before the journal's first event, no place of its own, and a
/// stored place past the journal's end. From a stored place it leaves the
/// reader's loop before the write. With no place of its own a reader that
/// writes kickoff records begins at the journal's tail and writes the
/// records it finds there; a candidate writes none, so it begins at the
/// journal's end and has no tail. The reader of a launch that speaks is run
/// from the same three places beside it, and writes the records.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_candidate_launchs_reader_writes_no_kickoff_record() {
    const MEMBER: &str = "kickoff-candidate";
    let launch = Launch::start().await;
    launch.kicked_off(MEMBER, &[]).await;
    let handle = launch.runtime.mob_handle();
    let journal_then = journal(&handle).await;
    let end = end_of(&journal_then);
    let records = frames_of(&handle, &journal_then);
    assert!(
        !records.is_empty(),
        "control: the journal holds kickoff records up to {end}"
    );

    // Where a reader begins, by its stored place, and whether its projection
    // is shown the events the journal held before it began: a reader with no
    // place of its own shows its projection none of them.
    let places = [
        ("a stored place before the journal", Some(0), true),
        ("no place", None, false),
        (
            "a stored place past the journal's end",
            Some(end + 1_000_000),
            false,
        ),
    ];
    for (round, (from, place, shown_the_journal)) in places.into_iter().enumerate() {
        for (speaks, who) in [(false, "candidate"), (true, "speaking")] {
            let mut reader = Reader::start(
                &handle,
                Reader::console_events_of(&handle),
                place,
                KICKOFF_TAIL_EVENTS,
                speaks,
            )
            .await;
            // A reader subscribes when its task first runs, and a candidate
            // writes nothing that would say its subscription stands. So
            // members are spawned, one at a time, until the reader shows its
            // projection an event past `end`: it takes its events one at a
            // time, so by then it has done all it does with the journal it
            // found.
            let mut shown = Vec::new();
            let mut past = false;
            for attempt in 0..20 {
                launch
                    .seated(&format!("after-the-{who}-reader-{round}-{attempt}"))
                    .await;
                if reader
                    .shown_past_within(end, Duration::from_secs(3), &mut shown)
                    .await
                {
                    past = true;
                    break;
                }
            }
            assert!(
                past,
                "control: the {who} reader with {from} shows its projection an event past {end}; \
                 it showed {shown:?}"
            );
            if shown_the_journal {
                assert_eq!(
                    shown.first(),
                    journal_then.first().map(|event| &event.cursor),
                    "control: the {who} reader with {from} is shown the journal from its first \
                     event"
                );
            } else {
                assert!(
                    shown.iter().all(|at| *at > end),
                    "control: the {who} reader with {from} shows its projection no event the \
                     journal held when it began; it showed {shown:?}"
                );
            }
            let written = reader.written().await;
            if speaks {
                // What a reader that speaks writes for the events after `end`
                // is left out, by their place.
                assert_eq!(
                    written
                        .into_iter()
                        .filter(|(at, _)| *at <= end)
                        .collect::<Vec<_>>(),
                    records,
                    "control: the speaking reader with {from} writes the kickoff records the \
                     journal held up to {end}"
                );
            } else {
                assert_eq!(
                    written,
                    Vec::new(),
                    "the candidate reader with {from} writes no kickoff record: none of the \
                     journal it found, none of what the mob recorded after"
                );
            }
            reader.stop().await;
        }
    }

    launch.stop().await;
}

/// A mob runs before the reader of its journal is made, and the reader
/// subscribes when its task first runs: a member that is spawned right
/// after its mob's entry is built can have its kickoff recorded before the
/// reader's subscription stands. A reader with no place
/// of its own in the journal therefore begins [`KICKOFF_TAIL_EVENTS`]
/// before the journal's end, and writes the kickoff records it finds there.
/// It does nothing else with those events: its projection is shown none of
/// them, and they move no stored place. (Its next start without a place
/// reads them again: a record shown again is one frame, by the row above.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_that_begins_after_a_kickoff_writes_its_records_and_nothing_else_of_them() {
    const MEMBER: &str = "kickoff-before-the-reader";
    let launch = Launch::start().await;
    launch.kicked_off(MEMBER, &[]).await;
    let handle = launch.runtime.mob_handle();
    let journal_then = journal(&handle).await;
    // The journal's end before the reader begins. The reader's own reading
    // of it is no earlier.
    let end = end_of(&journal_then);
    let records = frames_of(&handle, &journal_then);
    let (_, last_record) = records
        .last()
        .expect("control: the journal holds kickoff records");

    let mut reader = Reader::start(
        &handle,
        Reader::console_events_of(&handle),
        None,
        KICKOFF_TAIL_EVENTS,
        true,
    )
    .await;
    assert_eq!(
        reader
            .written_once_it_holds(last_record)
            .await
            .into_iter()
            .filter(|(place, _)| *place <= end)
            .collect::<Vec<_>>(),
        records,
        "a reader with no place of its own writes the kickoff records the journal held when \
         it began"
    );
    assert_eq!(
        reader.place().await.filter(|place| *place <= end),
        None,
        "the events before the reader began move no stored place"
    );

    // The reader has read its tail, so its subscription stands: what the
    // journal records from here on is no part of the tail.
    launch.seated("after-the-reader").await;
    let shown = reader.shown_until_past(end).await;
    assert_eq!(
        shown
            .iter()
            .filter(|place| **place <= end)
            .collect::<Vec<_>>(),
        Vec::<&u64>::new(),
        "the reader shows its projection no event the journal held when it began"
    );
    reader.stop().await;

    launch.stop().await;
}

/// A reader with a stored place reads on from it, as before: it writes the
/// kickoff records after its place and none before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_with_a_stored_place_writes_no_record_before_it() {
    let launch = Launch::start().await;
    launch.kicked_off("kickoff-before-the-place", &[]).await;
    let handle = launch.runtime.mob_handle();
    let journal_then = journal(&handle).await;
    let place = end_of(&journal_then);
    assert!(
        !kickoff_events(&journal_then).is_empty(),
        "control: the journal holds kickoff records up to {place}"
    );

    let mut reader = Reader::start(
        &handle,
        Reader::console_events_of(&handle),
        Some(place),
        KICKOFF_TAIL_EVENTS,
        true,
    )
    .await;
    let later = launch.kicked_off("kickoff-after-the-place", &[]).await;
    let last = later.last().expect("the later kickoff has records").cursor;
    launch.seated("after-the-later-kickoff").await;
    reader.shown_until_past(last).await;

    let journal_now = journal(&handle).await;
    let after_the_place: Vec<(u64, String)> = frames_of(&handle, &journal_now)
        .into_iter()
        .filter(|(at, _)| *at > place && *at <= last)
        .collect();
    assert_eq!(
        after_the_place.len(),
        later.len(),
        "control: the records after the place are the later kickoff's"
    );
    assert_eq!(
        reader
            .written()
            .await
            .into_iter()
            .filter(|(at, _)| *at <= last)
            .collect::<Vec<_>>(),
        after_the_place,
        "the reader wrote the records after its place and none before it"
    );
    reader.stop().await;

    launch.stop().await;
}

/// A stored place that lies past the journal's end is no place in this
/// journal (the journal of a mob created again under its id counts from one
/// again). A reader that finds one begins as a reader with no place does:
/// it writes the kickoff records of the journal's tail, each once, shows
/// its projection none of those events, and stores a place of this journal
/// with the first event after them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_whose_place_is_past_the_journals_end_begins_at_the_tail() {
    const MEMBER: &str = "kickoff-before-a-stale-place";
    let launch = Launch::start().await;
    launch.kicked_off(MEMBER, &[]).await;
    let handle = launch.runtime.mob_handle();
    let journal_then = journal(&handle).await;
    let end = end_of(&journal_then);
    let records = frames_of(&handle, &journal_then);
    let (_, last_record) = records
        .last()
        .expect("control: the journal holds kickoff records");

    let mut reader = Reader::start(
        &handle,
        Reader::console_events_of(&handle),
        Some(end + 1_000),
        KICKOFF_TAIL_EVENTS,
        true,
    )
    .await;
    assert_eq!(
        reader
            .written_once_it_holds(last_record)
            .await
            .into_iter()
            .filter(|(place, _)| *place <= end)
            .collect::<Vec<_>>(),
        records,
        "the reader wrote each kickoff record of the journal's tail once"
    );
    // The reader has read its tail, so its subscription stands: what the
    // journal records from here on is no part of the tail.
    launch.seated("after-the-stale-place").await;
    let shown = reader.shown_until_past(end).await;
    assert_eq!(
        shown
            .iter()
            .filter(|place| **place <= end)
            .collect::<Vec<_>>(),
        Vec::<&u64>::new(),
        "the reader shows its projection no event the journal held when it began"
    );
    // The place is stored after the record of an event is written: read it
    // once the reader is past another event.
    let end_now = end_of(&journal(&handle).await);
    launch.seated("after-the-first-place").await;
    reader.shown_until_past(end_now).await;
    let place = reader.place().await;
    assert!(
        place.is_some_and(|place| place > end && place < end + 1_000),
        "the reader's stored place is a place of this journal again: {place:?}"
    );
    reader.stop().await;

    launch.stop().await;
}

/// The tail has a bound: a reader with no place of its own looks
/// [`KICKOFF_TAIL_EVENTS`] events back and no further, so a kickoff a longer
/// journal recorded before them has no frame. The row states the bound and
/// shows it with a shorter tail, one that begins after an earlier kickoff:
/// the reader writes the kickoff inside its tail and not the one before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_with_no_place_looks_no_further_back_than_its_tail() {
    assert_eq!(KICKOFF_TAIL_EVENTS, 1_024);
    assert_eq!(
        KickoffRecords::of(ConsoleEventStore::new()).tail_events(),
        KICKOFF_TAIL_EVENTS,
        "a launch's reader looks that far back"
    );

    let launch = Launch::start().await;
    let early = launch.kicked_off("kickoff-before-the-tail", &[]).await;
    // Events between the two kickoffs: the tail below begins among them, or
    // at the early kickoff's last record.
    launch.seated("between-the-kickoffs").await;
    launch.seated("also-between-the-kickoffs").await;
    let inside = launch.kicked_off("kickoff-in-the-tail", &[]).await;
    let handle = launch.runtime.mob_handle();
    let end = end_of(&journal(&handle).await);
    let last_early = early.last().expect("the early kickoff has records").cursor;
    let last_inside = inside
        .last()
        .expect("the kickoff in the tail has records")
        .cursor;
    assert!(
        last_early < last_inside && last_inside <= end,
        "control: the early kickoff ({early:?}) lies before the other ({inside:?}), in a \
         journal that ends at {end}"
    );
    // A tail that begins after the early kickoff's last record. Where the
    // journal has grown by the time the reader begins, its tail begins
    // later still.
    let tail = end - last_early;

    let reader = Reader::start(
        &handle,
        Reader::console_events_of(&handle),
        None,
        tail,
        true,
    )
    .await;
    let written: BTreeSet<String> = reader
        .written_once_it_holds(&frame_id(&handle, last_inside))
        .await
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(
        written.contains(&frame_id(&handle, last_inside)),
        "control: the reader wrote the last record of the kickoff inside its tail: {written:?}"
    );
    let of_the_early: BTreeSet<String> = early
        .iter()
        .map(|record| frame_id(&handle, record.cursor))
        .collect();
    assert_eq!(
        written.intersection(&of_the_early).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "no record further back than the tail is written"
    );
    reader.stop().await;

    launch.stop().await;
}

const ROOT: &str = "root@example.test";
const CALLER: &str = "caller@example.test";

/// Everyone may view every agent but the ones labelled `tier=secret`, which
/// only the administrator views.
fn access() -> AccessController {
    AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec![ROOT.to_string()],
        rules: vec![
            AccessRule {
                id: "everyone-views".to_string(),
                actions: vec!["agent.view".to_string()],
                agents: vec!["*".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "hide-secret".to_string(),
                effect: AccessEffect::Deny,
                actions: vec!["agent.view".to_string()],
                match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("the access configuration is valid")
}

/// The view of `subject` on a console that identifies its people.
fn view_of(controller: &AccessController, subject: &str) -> crate::access::AccessView {
    controller.view_for_subject(Some(subject)).on_console(true)
}

/// The newest frames stored under `identity`; under every identity where
/// none is named.
fn recent(identity: Option<&str>) -> ConsoleTimelineWindowQuery {
    ConsoleTimelineWindowQuery {
        mode: ConsoleTimelineMode::Recent,
        identity: identity.map(ToString::to_string),
        limit: 500,
        ..ConsoleTimelineWindowQuery::default()
    }
}

/// The frames `subject` reads through the two doors every timeline surface
/// decides by: the window (the page a request answers) and the stream's
/// decision on each stored frame. A read that names an `identity` is the
/// read of one agent's records, which also answers the records under a name
/// no member holds now, to whoever may read them. A read that names none
/// answers the records of the members the console lists.
async fn read_by(
    aggregator: &MetaConsoleAggregator,
    controller: &AccessController,
    subject: &str,
    identity: Option<&str>,
) -> [(&'static str, Vec<ConsoleFrame>); 2] {
    let decider = TimelineFrameDecider::new(view_of(controller, subject));
    let filter: &TimelineFrameFilter<'_> = &|frame: &ConsoleFrame| decider.visible(frame);
    let window = aggregator
        .query_timeline_windowed_for(recent(identity), Some(filter))
        .await
        .expect("the window is read")
        .frames;
    let view = view_of(controller, subject);
    let stream = aggregator
        .query_timeline_windowed_stored_for(recent(identity), None)
        .await
        .expect("the stored window is read")
        .frames
        .into_iter()
        .filter(|frame| timeline_frame_visible_to(&view, frame))
        .collect();
    [("window", window), ("stream", stream)]
}

/// Whether what `subject` reads, of each identity of `identities` and of
/// every identity at once, holds `text` anywhere.
async fn reads_the_text(
    aggregator: &MetaConsoleAggregator,
    controller: &AccessController,
    subject: &str,
    identities: &[&str],
    text: &str,
) -> bool {
    let mut reads: Vec<Option<&str>> = identities.iter().copied().map(Some).collect();
    reads.push(None);
    for identity in reads {
        for (_, frames) in read_by(aggregator, controller, subject, identity).await {
            if serde_json::to_string(&frames)
                .expect("frames serialize")
                .contains(text)
            {
                return true;
            }
        }
    }
    false
}

/// The kickoff frames among `frames`, as their id and the error they carry.
fn kickoffs(frames: &[ConsoleFrame]) -> BTreeMap<String, Option<String>> {
    frames
        .iter()
        .filter(|frame| frame.kind == KIND)
        .map(|frame| {
            (
                frame.id.clone(),
                frame.payload["error"].as_str().map(ToString::to_string),
            )
        })
        .collect()
}

/// A failed kickoff's frame carries the reason, and it is read by exactly
/// the people who may view the member: a person the rules let view it reads
/// the frame and the reason; a person they do not reads neither, in the
/// window or on the stream; an administrator reads both members'.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_record_and_its_error_are_read_by_whoever_may_view_the_member() {
    const OPEN: &str = "kickoff-open";
    const SECRET: &str = "kickoff-secret";
    const OPEN_REASON: &str = "the open member's first turn could not start";
    const SECRET_REASON: &str = "the secret member's first turn named a private thing";
    let launch = Launch::start().await;
    launch.kicked_off(OPEN, &[("tier", "public")]).await;
    launch.kicked_off(SECRET, &[("tier", "secret")]).await;
    let handle = launch.runtime.mob_handle();
    let console_events = launch.runtime.console_events();
    let journal = journal(&handle).await;
    // Places far past the journal's end, which no record of the mob's own
    // comes to stand at while the row runs.
    let top = end_of(&journal) + 1_000_000;

    // A failed record of each member's kickoff, as its mob would write it.
    let mut failed = BTreeMap::new();
    for (member, reason, cursor) in [
        (OPEN, OPEN_REASON, top + 1),
        (SECRET, SECRET_REASON, top + 2),
    ] {
        let last = kickoff_events_of(&journal, member)
            .pop()
            .expect("the journal holds the member's kickoff");
        let record = record_like(&last, cursor, |kind| {
            kind["kickoff"]["phase"] = json!("failed");
            kind["kickoff"]["error"] = json!(reason);
        });
        assert!(
            record_member_kickoff(&handle, &console_events, &record).await,
            "control: the failed record of {member} is written"
        );
        failed.insert(member, frame_id(&handle, cursor));
    }
    let open = format!("{NAMESPACE}/{OPEN}");
    let secret = format!("{NAMESPACE}/{SECRET}");
    for (member, identity) in [(OPEN, &open), (SECRET, &secret)] {
        let frame = frame_with_id(&launch.aggregator, identity, &failed[member]).await;
        assert!(
            frame.source.member_provenance.is_some(),
            "control: the failed record of {member} is stored with the member's witness (it \
             names the session {:?})",
            frame.session_id
        );
    }

    let controller = access();
    let caller_reads_open =
        read_by(&launch.aggregator, &controller, CALLER, Some(open.as_str())).await;
    for (door, frames) in caller_reads_open {
        assert_eq!(
            kickoffs(&frames).get(&failed[OPEN]),
            Some(&Some(OPEN_REASON.to_string())),
            "{door}: a person who may view the member reads its failed kickoff and the reason"
        );
    }
    let caller_reads_secret = read_by(
        &launch.aggregator,
        &controller,
        CALLER,
        Some(secret.as_str()),
    )
    .await;
    for (door, frames) in caller_reads_secret {
        assert_eq!(
            ids(&frames),
            Vec::<String>::new(),
            "{door}: a person who may not view the member reads no frame of it"
        );
    }
    assert!(
        !reads_the_text(
            &launch.aggregator,
            &controller,
            CALLER,
            &[open.as_str(), secret.as_str()],
            SECRET_REASON
        )
        .await,
        "the reason of the member's failed kickoff is in nothing the person reads"
    );
    for (member, identity, reason) in [(OPEN, &open, OPEN_REASON), (SECRET, &secret, SECRET_REASON)]
    {
        let root_reads = read_by(
            &launch.aggregator,
            &controller,
            ROOT,
            Some(identity.as_str()),
        )
        .await;
        for (door, frames) in root_reads {
            assert_eq!(
                kickoffs(&frames).get(&failed[member]),
                Some(&Some(reason.to_string())),
                "{door}: an administrator reads the failed kickoff of {member}"
            );
        }
    }

    launch.stop().await;
}

/// A record the reader cannot tie to the seat it is of gets no member
/// witness: a record of another kickoff of the member (it was respawned or
/// replaced since), a record that names no objective, and a record of a
/// member the roster does not hold. Each is one frame, under the name the
/// journal gives the member, that names no session and no role; a person
/// who may view the member reads none of them and an administrator reads
/// them all. And each costs at most one read of the roster: a record with
/// no objective is not asked for, and a row that is gone is not asked for
/// again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_tied_to_no_seat_is_one_frame_with_no_witness_and_one_read() {
    const MEMBER: &str = "kickoff-untied";
    const GONE: &str = "kickoff-gone";
    const REASON: &str = "a first turn that failed before its member was replaced";
    let launch = Launch::start().await;
    launch.kicked_off(MEMBER, &[("tier", "public")]).await;
    let handle = launch.runtime.mob_handle();
    let console_events = launch.runtime.console_events();
    let journal = journal(&handle).await;
    // Places far past the journal's end, which no record of the mob's own
    // comes to stand at while the row runs.
    let top = end_of(&journal) + 1_000_000;
    let last = kickoff_events_of(&journal, MEMBER)
        .pop()
        .expect("the journal holds the member's kickoff");
    let failed = |kind: &mut Value| {
        kind["kickoff"]["phase"] = json!("failed");
        kind["kickoff"]["error"] = json!(REASON);
    };

    let of_another_kickoff = record_like(&last, top + 1, |kind| {
        failed(kind);
        kind["kickoff"]["objective_id"] = json!(uuid::Uuid::new_v4().to_string());
    });
    let of_no_objective = record_like(&last, top + 2, |kind| {
        failed(kind);
        kind["kickoff"]
            .as_object_mut()
            .expect("a kickoff record")
            .remove("objective_id");
    });
    let of_a_member_that_is_gone = record_like(&last, top + 3, |kind| {
        failed(kind);
        kind["member"] = json!(crate::member_comms_id::mob_member_id(GONE).as_str());
    });

    let mut untied = Vec::new();
    for (record, member, reads) in [
        (&of_another_kickoff, MEMBER, 1),
        (&of_no_objective, MEMBER, 0),
        (&of_a_member_that_is_gone, GONE, 1),
    ] {
        let read = ROSTER_READS
            .scope(std::cell::Cell::new(0), async {
                assert!(
                    record_member_kickoff(&handle, &console_events, record).await,
                    "control: the record at {} is written",
                    record.cursor
                );
                ROSTER_READS.with(std::cell::Cell::get)
            })
            .await;
        assert_eq!(
            read, reads,
            "the roster reads the record at {} cost",
            record.cursor
        );
        untied.push((
            frame_id(&handle, record.cursor),
            format!("{NAMESPACE}/{member}"),
        ));
    }

    for (id, identity) in &untied {
        let frame = frame_with_id(&launch.aggregator, identity, id).await;
        assert_eq!(frame.payload["error"], json!(REASON), "{id}");
        assert_eq!(frame.session_id, None, "{id} names no session");
        assert_eq!(frame.payload.get("session_id"), None, "{id}");
        assert_eq!(frame.payload.get("role"), None, "{id} names no role");
        assert!(
            frame.source.member_provenance.is_none(),
            "{id} is stored with no member witness"
        );
    }

    let controller = access();
    let member = format!("{NAMESPACE}/{MEMBER}");
    let gone = format!("{NAMESPACE}/{GONE}");
    let caller_reads_the_member = read_by(
        &launch.aggregator,
        &controller,
        CALLER,
        Some(member.as_str()),
    )
    .await;
    for (door, frames) in caller_reads_the_member {
        let read = kickoffs(&frames);
        assert!(
            !read.is_empty(),
            "{door} control: the person reads the member's own kickoff"
        );
        for (id, _) in &untied {
            assert_eq!(read.get(id), None, "{door}: the person does not read {id}");
        }
    }
    let caller_reads_the_gone =
        read_by(&launch.aggregator, &controller, CALLER, Some(gone.as_str())).await;
    for (door, frames) in caller_reads_the_gone {
        assert_eq!(
            ids(&frames),
            Vec::<String>::new(),
            "{door}: the person reads no record of a member the roster does not hold"
        );
    }
    assert!(
        !reads_the_text(
            &launch.aggregator,
            &controller,
            CALLER,
            &[member.as_str(), gone.as_str()],
            REASON
        )
        .await,
        "the reason is in nothing the person reads"
    );
    for (id, identity) in &untied {
        let root_reads = read_by(
            &launch.aggregator,
            &controller,
            ROOT,
            Some(identity.as_str()),
        )
        .await;
        for (door, frames) in root_reads {
            assert_eq!(
                kickoffs(&frames).get(id),
                Some(&Some(REASON.to_string())),
                "{door}: an administrator reads {id}"
            );
        }
    }

    launch.stop().await;
}

/// A pending record of `member` that `first`, a pending record the journal
/// holds, is copied into: placed at `cursor`, under an objective the mob
/// gives no member.
fn pending_record_of(first: &MobEvent, cursor: u64, member: &str) -> MobEvent {
    record_like(first, cursor, |kind| {
        assert_eq!(
            kind["kickoff"]["phase"],
            json!("pending"),
            "control: the first record of a kickoff is its pending one"
        );
        kind["member"] = json!(crate::member_comms_id::mob_member_id(member).as_str());
        kind["kickoff"]["objective_id"] = json!(uuid::Uuid::new_v4().to_string());
    })
}

/// Write `record`: the roster reads it cost.
async fn written(
    handle: &MobHandle,
    console_events: &ConsoleEventStore,
    record: &MobEvent,
) -> usize {
    ROSTER_READS
        .scope(std::cell::Cell::new(0), async {
            assert!(
                record_member_kickoff(handle, console_events, record).await,
                "control: the record at {} is written",
                record.cursor
            );
            ROSTER_READS.with(std::cell::Cell::get)
        })
        .await
}

/// A pending record is the one record of a kickoff a reader can be shown
/// before its member is on the roster: a mob appends it when it admits the
/// spawn and seats the member later in that spawn. The reader does not wait
/// for the seating. Such a record costs one read of the roster and is one
/// frame with no witness, which names no session and no role, and the frame
/// stays as it was written when the member is seated afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_record_read_before_its_member_is_on_the_roster_has_no_witness() {
    const FIRST: &str = "kickoff-seated";
    const LATER: &str = "kickoff-seated-later";
    let launch = Launch::start().await;
    launch.kicked_off(FIRST, &[]).await;
    let handle = launch.runtime.mob_handle();
    let console_events = launch.runtime.console_events();
    let journal = journal(&handle).await;
    // A place far past the journal's end, which no record of the mob's own
    // comes to stand at while the row runs.
    let top = end_of(&journal) + 1_000_000;
    let first = kickoff_events_of(&journal, FIRST)
        .into_iter()
        .next()
        .expect("the journal holds the member's kickoff");

    // The pending record of a member the roster does not hold.
    let record = pending_record_of(&first, top + 1, LATER);
    assert_eq!(
        written(&handle, &console_events, &record).await,
        1,
        "a pending record whose member is not on the roster costs one read of the roster"
    );
    let id = frame_id(&handle, record.cursor);
    let identity = format!("{NAMESPACE}/{LATER}");
    let frame = frame_with_id(&launch.aggregator, &identity, &id).await;
    assert_eq!(frame.payload["phase"], json!("pending"), "{id}");
    assert_eq!(frame.session_id, None, "{id} names no session");
    assert_eq!(frame.payload.get("role"), None, "{id} names no role");
    assert!(
        frame.source.member_provenance.is_none(),
        "{id} is stored with no member witness"
    );

    // The member is seated afterwards, and its kickoff runs: the frame of
    // the record that was read before is as it was written.
    launch.kicked_off(LATER, &[]).await;
    let frame = frame_with_id(&launch.aggregator, &identity, &id).await;
    assert_eq!(
        frame.session_id, None,
        "{id} names no session after its member was seated"
    );
    assert!(
        frame.source.member_provenance.is_none(),
        "{id} has no member witness after its member was seated"
    );

    launch.stop().await;
}

/// A pending record that is read once its member is on the roster carries
/// the seat, as every later record of the kickoff does: a reader that is
/// shown the record late (it begins after the spawn, or is shown the record
/// again after a restart) reads the row of that kickoff. Here the member's
/// own pending record is written again at a place of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_record_read_after_its_member_is_seated_carries_the_seat() {
    const MEMBER: &str = "kickoff-read-late";
    let launch = Launch::start().await;
    launch.kicked_off(MEMBER, &[]).await;
    let handle = launch.runtime.mob_handle();
    let console_events = launch.runtime.console_events();
    let journal = journal(&handle).await;
    // A place far past the journal's end, which no record of the mob's own
    // comes to stand at while the row runs.
    let top = end_of(&journal) + 1_000_000;
    let pending = kickoff_events_of(&journal, MEMBER)
        .into_iter()
        .next()
        .expect("the journal holds the member's kickoff");
    let session = handle
        .get_member(&crate::member_comms_id::mob_member_id(MEMBER))
        .await
        .expect("the roster is read")
        .expect("the member is on the roster")
        .bridge_session_id()
        .expect("the member has a session")
        .to_string();

    let late = record_like(&pending, top + 1, |kind| {
        assert_eq!(
            kind["kickoff"]["phase"],
            json!("pending"),
            "control: the first record of a kickoff is its pending one"
        );
    });
    assert_eq!(
        written(&handle, &console_events, &late).await,
        1,
        "a pending record of a seated member costs one read of the roster"
    );
    let id = frame_id(&handle, late.cursor);
    let frame = frame_with_id(&launch.aggregator, &format!("{NAMESPACE}/{MEMBER}"), &id).await;
    assert_eq!(frame.payload["phase"], json!("pending"), "{id}");
    assert_eq!(frame.payload["role"], json!("worker"), "{id}");
    assert_eq!(
        frame.session_id.as_deref(),
        Some(session.as_str()),
        "{id} names the member's session"
    );
    let witness = frame
        .source
        .member_provenance
        .as_ref()
        .unwrap_or_else(|| panic!("{id} is stored with its member's witness"));
    assert_eq!(
        witness.identity.session_id.as_deref(),
        Some(session.as_str()),
        "{id}"
    );

    launch.stop().await;
}

/// Whether `handle`'s mob holds a lifecycle operation of `member` in flight,
/// its spawn among them, in the state it last published.
async fn in_flight(handle: &MobHandle, member: &str) -> bool {
    matches!(
        handle
            .wait_member_lifecycle_settled(
                &crate::member_comms_id::mob_member_id(member),
                Duration::ZERO
            )
            .await,
        Ok(MemberLifecycleSettlement::StillInFlight)
    )
}

/// The reader of a mob's journal is one task for all the mob's events, and
/// no kickoff record makes it wait: while the mob holds one member's spawn
/// in flight, what it records of another member is shown to the reader and
/// written, with no dependence on the first spawn's end.
///
/// A spawn is held in flight here: its mob has admitted it and seated its
/// member, and the lookup the mob makes to ready the member for its kickoff
/// does not return. Another member is then spawned into the same mob, and
/// each record of its kickoff becomes a frame of the log while the first
/// spawn is still in flight. The held spawn is then let go on, and ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reader_takes_a_mobs_later_events_while_a_spawn_is_in_flight() {
    const HELD: &str = "kickoff-spawn-held";
    const LATER: &str = "kickoff-of-a-later-member";
    let launch = Launch::start().await;
    let handle = launch.runtime.mob_handle();

    // The held spawn: admitted by its mob and in flight there. Its call is
    // polled here until the mob looks the member's event injector up to
    // ready the seated member for its kickoff; the mob's own tasks carry the
    // spawn from there. A mob looks injectors up before that too, this
    // member's and other members': only the lookup of the session the
    // roster holds the member under is held.
    let held = launch.sessions.hold_event_injector_lookups_when({
        let handle = handle.clone();
        move |session_id| {
            let handle = handle.clone();
            Box::pin(async move {
                handle
                    .get_member(&crate::member_comms_id::mob_member_id(HELD))
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|row| row.bridge_session_id() == Some(&session_id))
            })
        }
    });
    let mut spawn = Box::pin(launch.runtime.spawn(SpawnMemberSpec::from_wire(
        "worker".to_string(),
        HELD.to_string(),
        None,
        None,
        None,
    )));
    tokio::select! {
        _ = &mut spawn => {
            panic!("control: the held spawn ended before the lookup of its member's injector")
        }
        () = held.wait_until_entered() => {}
    }
    let give_up = tokio::time::Instant::now() + FRAMES_WITHIN;
    while kickoff_events_of(&journal(&handle).await, HELD).is_empty() {
        assert!(
            tokio::time::Instant::now() < give_up,
            "control: the mob has admitted the held spawn, whose kickoff is in its journal"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        in_flight(&handle, HELD).await,
        "control: the mob holds the spawn in flight"
    );

    // Another member of the same mob is spawned and kicked off: the reader
    // is shown its records and writes them.
    let records = tokio::time::timeout(Duration::from_secs(30), launch.kicked_off(LATER, &[]))
        .await
        .expect("the later member's spawn and kickoff do not wait for the held spawn");
    let frames = kickoff_frames(
        &launch.aggregator,
        &format!("{NAMESPACE}/{LATER}"),
        records.len(),
    )
    .await;
    assert_eq!(
        ids(&frames),
        records
            .iter()
            .map(|record| frame_id(&handle, record.cursor))
            .collect::<Vec<_>>(),
        "the later member's kickoff has a frame for each of its records"
    );
    assert!(
        in_flight(&handle, HELD).await,
        "control: the first spawn was still in flight when the later member's frames were in \
         the log"
    );

    // The held spawn goes on and ends.
    held.release();
    assert!(
        tokio::time::timeout(Duration::from_secs(20), &mut spawn)
            .await
            .expect("the held spawn ends once the lookup answers")
            .is_ok(),
        "control: the held spawn seats its member and ends"
    );
    // The call is over, and with it its hold on the launch's runtime, which
    // the launch's stop takes.
    drop(spawn);

    launch.stop().await;
}

/// On a console that identifies people, a pending record that was read
/// before its member was on the roster is read by administrators only, and
/// whoever may view the member reads its kickoff from the records that are
/// written once the member is seated. The console of this row identifies
/// people and has access control on; the rule for a frame with no witness
/// asks only the first. Here the pending record of a member is written
/// before the member is spawned, as a reader of the live journal is shown
/// it; the member is then spawned and its kickoff runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewer_reads_a_kickoff_from_its_seating_on_and_an_administrator_its_pending_record_too()
{
    const FIRST: &str = "kickoff-shape";
    const MEMBER: &str = "kickoff-viewed";
    let launch = Launch::start().await;
    launch.kicked_off(FIRST, &[("tier", "public")]).await;
    let handle = launch.runtime.mob_handle();
    let console_events = launch.runtime.console_events();
    let journal = journal(&handle).await;
    // A place far past the journal's end, which no record of the mob's own
    // comes to stand at while the row runs.
    let top = end_of(&journal) + 1_000_000;
    let first = kickoff_events_of(&journal, FIRST)
        .into_iter()
        .next()
        .expect("the journal holds the first member's kickoff");

    let early = pending_record_of(&first, top + 1, MEMBER);
    assert_eq!(
        written(&handle, &console_events, &early).await,
        1,
        "control: the pending record is written before its member is on the roster"
    );
    let early_id = frame_id(&handle, early.cursor);

    let records = launch.kicked_off(MEMBER, &[("tier", "public")]).await;
    let identity = format!("{NAMESPACE}/{MEMBER}");
    let frames = kickoff_frames(&launch.aggregator, &identity, records.len() + 1).await;
    assert!(
        ids(&frames).contains(&early_id),
        "control: the log holds the frame of the pending record that was read early"
    );
    let seated: Vec<String> = records
        .iter()
        .filter(|record| record.phase != "pending")
        .map(|record| frame_id(&handle, record.cursor))
        .collect();
    assert!(
        !seated.is_empty(),
        "control: the kickoff has records after its pending one: {records:?}"
    );

    let controller = access();
    let caller_reads = read_by(
        &launch.aggregator,
        &controller,
        CALLER,
        Some(identity.as_str()),
    )
    .await;
    for (door, frames) in caller_reads {
        let read = kickoffs(&frames);
        for id in &seated {
            assert!(
                read.contains_key(id),
                "{door}: a person who may view the member reads {id}, which was written once \
                 the member was seated"
            );
        }
        assert!(
            !read.contains_key(&early_id),
            "{door}: and does not read the pending record that was read before the member was \
             on the roster"
        );
    }
    let root_reads = read_by(
        &launch.aggregator,
        &controller,
        ROOT,
        Some(identity.as_str()),
    )
    .await;
    for (door, frames) in root_reads {
        let read = kickoffs(&frames);
        for id in seated.iter().chain([&early_id]) {
            assert!(read.contains_key(id), "{door}: an administrator reads {id}");
        }
    }

    launch.stop().await;
}

/// A member can be on the roster under a generated runtime alias
/// (`rt:<identity>:<n>`) without being an identity of its mob. Its kickoff's
/// records are Console events all the same, and they are keyed on the
/// identity the alias is of, as every Console event of such a member is:
/// none is keyed on the alias of the one incarnation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_records_of_a_member_named_by_a_runtime_alias_are_keyed_on_its_identity() {
    const ALIAS: &str = "rt:builder:0";
    const IDENTITY: &str = "builder";
    let launch = Launch::start().await;
    let handle = launch.runtime.mob_handle();
    let mut spec = SpawnMemberSpec::from_wire(
        "worker".to_string(),
        ALIAS.to_string(),
        Some("Report what you find.".to_string().into()),
        None,
        None,
    );
    spec.identity = crate::member_comms_id::mob_member_id(ALIAS);
    handle
        .spawn_spec(spec)
        .await
        .expect("a member named by a runtime alias spawns");

    // The member's kickoff to its end, in the journal.
    let give_up = tokio::time::Instant::now() + KICKOFF_ENDS_WITHIN;
    let records = loop {
        let records = kickoff_events_of(&journal(&handle).await, ALIAS);
        let ended = records.last().is_some_and(|event| {
            let kind =
                serde_json::to_value(&event.kind).expect("a journal event's kind serializes");
            matches!(
                kind["kickoff"]["phase"].as_str(),
                Some("started" | "failed" | "cancelled")
            )
        });
        if ended {
            break records;
        }
        assert!(
            tokio::time::Instant::now() < give_up,
            "the kickoff of {ALIAS} reached no end; its records: {records:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    // The Console events of those records, once each is written.
    let console_events = launch.runtime.console_events();
    let give_up = tokio::time::Instant::now() + FRAMES_WITHIN;
    let written = loop {
        let written: Vec<(String, String)> = console_events
            .replay_all(None)
            .await
            .expect("the mob's console events are read")
            .into_iter()
            .filter(|event| event.event_type == KIND)
            .map(|event| (event.event_id, event.identity))
            .collect();
        if written.len() >= records.len() || tokio::time::Instant::now() >= give_up {
            break written;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert_eq!(
        written,
        records
            .iter()
            .map(|event| (frame_id(&handle, event.cursor), IDENTITY.to_string()))
            .collect::<Vec<_>>(),
        "each record of the member's kickoff is one Console event under the identity its alias \
         is of"
    );

    launch.stop().await;
}
