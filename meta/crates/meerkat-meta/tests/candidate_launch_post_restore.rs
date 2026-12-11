//! What a candidate launch leaves to the launch that speaks.
//!
//! A launch that does not speak for the composition of its mob storage
//! certifies that composition without acting for it. What a process that
//! ended left unfinished in the stores is acting to take up: a temporary
//! council to seal, a council's or a fork's outcome to deliver to the member
//! that waits for it. A candidate launch takes up none of it, and the launch
//! that speaks finds each record as the earlier process left it and deals
//! with it itself, once.
//!
//! Each row writes a state directory with an authoritative launch, leaves a
//! record for the next launch in it, runs a second launch over it and
//! compares the whole directory before and after.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use meerkat_core::types::{ContentInput, HandlingMode};
use meerkat_meta::mob_composition_manifest::CompositionAuthority;
use meerkat_meta::{MobBootstrapOptions, MobBootstrapSpec, UnifiedRuntime};
use meerkat_mob::store::{
    SqliteTemporaryCouncilStore, TemporaryCouncilRecord, TemporaryCouncilStore,
};
use meerkat_mob::temporary_council::TemporaryCouncilId;
use meerkat_mob::{AgentIdentity, MobDefinition, SpawnMemberSpec};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[path = "support/directory_census.rs"]
mod directory_census;
use directory_census::{census_changes, copy_state, state_census};

#[path = "support/live_copy.rs"]
mod live_copy;
use live_copy::copy_live_state;

#[path = "support/reopen_in_process.rs"]
mod reopen_in_process;
use reopen_in_process::shut_down_for_reopen;

/// How long a candidate launch of these rows is left up before the directory
/// is compared: the passes that take up a predecessor's records start as
/// soon as the launch's mob set is restored.
const CANDIDATE_WATCH: Duration = Duration::from_secs(6);

/// How long a launch that speaks is given to deal with a record.
const AUTHORITATIVE_BOUND: Duration = Duration::from_secs(60);

/// The launch mob's definition, under an id of the directory `mob_of`.
fn definition(mob_of: &Path) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        "[mob]\nid = \"candidate-leaves-{}\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
         runtime_mode = \"turn_driven\"\nexternal_addressable = true\n\
         [profiles.worker.tools]\ncomms = true\n",
        uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            mob_of.as_os_str().as_encoded_bytes()
        )
    ))
    .unwrap()
}

/// The definition a temporary council's own mob is created from.
fn council_mob_definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
         runtime_mode = \"turn_driven\"\n[profiles.worker.tools]\ncomms = true\n"
    ))
    .unwrap()
}

/// A runtime over the state directory `state` whose launch supplies its own
/// mob spec of the given composition authority. The mob is the one of the
/// directory `mob_of`: the state directory itself, or the directory `state`
/// is a copy of.
async fn launch(mob_of: &Path, state: &Path, authority: CompositionAuthority) -> UnifiedRuntime {
    let (storage, provenance) =
        meerkat_meta::mob_composition_manifest::persistent_mob_storage(state.join("mob.sqlite3"))
            .unwrap();
    let spec = MobBootstrapSpec::persistent(
        definition(mob_of),
        storage,
        provenance,
        state.to_path_buf(),
        16,
    )
    .await
    .unwrap()
    .with_child_application_tool_policy(meerkat_core::ApplicationToolPolicyBinding::Unmanaged)
    .with_composition_authority(authority)
    .with_options(MobBootstrapOptions {
        allow_ephemeral_sessions: false,
        notify_orchestrator_on_resume: false,
        default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
    });
    Box::pin(
        UnifiedRuntime::builder()
            .mob_spec(spec)
            .module_config(meerkat_meta::MetaConfig {
                modules: vec![],
                discovery: meerkat_meta::DiscoverySpec {
                    namespace: "candidate-leaves".into(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            })
            .timeout(Duration::from_secs(10))
            .persistent_state(state)
            .build(),
    )
    .await
    .unwrap()
}

/// The rows of a copy of a state directory that hold `needle`, counted by
/// table name.
fn rows_holding_in(copy: &Path, needle: &str) -> BTreeMap<String, usize> {
    fn databases(directory: &Path, found: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                databases(&path, found);
            } else if std::fs::read(&path)
                .is_ok_and(|bytes| bytes.starts_with(b"SQLite format 3\0"))
            {
                found.push(path);
            }
        }
    }
    let mut paths = Vec::new();
    databases(copy, &mut paths);
    let mut found = BTreeMap::new();
    for path in paths {
        let Ok(connection) = rusqlite::Connection::open(&path) else {
            continue;
        };
        let tables: Vec<String> = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|table| table.unwrap())
            .collect();
        for table in tables {
            let mut statement = connection
                .prepare(&format!("SELECT * FROM \"{}\"", table.replace('"', "\"\"")))
                .unwrap();
            let columns = statement.column_count();
            let mut count = 0;
            let mut rows = statement.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let mut text = String::new();
                for column in 0..columns {
                    if let rusqlite::types::ValueRef::Text(bytes)
                    | rusqlite::types::ValueRef::Blob(bytes) = row.get_ref(column).unwrap()
                    {
                        text.push_str(&String::from_utf8_lossy(bytes));
                    }
                    text.push('|');
                }
                if text.contains(needle) {
                    count += 1;
                }
            }
            if count > 0 {
                *found.entry(table).or_insert(0) += count;
            }
        }
    }
    found
}

/// The rows of the stopped state directory `state` that hold `needle`,
/// counted by table name, read from a copy.
fn rows_holding(state: &Path, needle: &str) -> BTreeMap<String, usize> {
    let copy = tempfile::tempdir().unwrap();
    copy_state(state, copy.path());
    rows_holding_in(copy.path(), needle)
}

/// Wait, while a launch is up over `state`, until a message that holds
/// `needle` stands in a session's transcript: the outcome has reached the
/// member it was owed to. `false` when the bound passes first.
async fn reaches_a_session(state: &Path, needle: &str, bound: Duration) -> bool {
    let deadline = std::time::Instant::now() + bound;
    loop {
        let copy = tempfile::tempdir().unwrap();
        copy_live_state(state, copy.path());
        if rows_holding_in(copy.path(), needle).contains_key("session_strand_messages") {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// How often the outcome that holds `needle` reached a session, in the
/// stopped directory `state`.
fn times_delivered(state: &Path, needle: &str) -> usize {
    rows_holding(state, needle)
        .get("session_strand_messages")
        .copied()
        .unwrap_or(0)
}

/// A member of the launch mob that has taken one turn, so that its session
/// is stored: the member an outcome of these rows is owed to. Its session.
async fn member_with_a_stored_session(
    runtime: &UnifiedRuntime,
    name: &str,
) -> meerkat_core::SessionId {
    runtime
        .spawn(SpawnMemberSpec::host_root(
            "worker",
            AgentIdentity::from(name),
        ))
        .await
        .unwrap();
    let admission = runtime
        .start_member_turn(
            name,
            ContentInput::Text("a first turn".into()),
            HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await
        .unwrap();
    let session = meerkat_core::SessionId::parse(&admission.session_id).unwrap();
    tokio::time::timeout(Duration::from_secs(30), admission.turn.wait())
        .await
        .expect("the member's first turn ends")
        .expect("the member's first turn runs");
    session
}

/// The council record `council_id` of the state directory `state`.
async fn council_record(state: &Path, council_id: &TemporaryCouncilId) -> TemporaryCouncilRecord {
    SqliteTemporaryCouncilStore::open(&state.join("council.sqlite3"))
        .unwrap()
        .load(council_id)
        .await
        .unwrap()
        .expect("the council's record")
}

/// Wait until the council record `council_id` of `state` answers `ready`,
/// while a launch is up over the directory. `None` when the bound passes
/// first.
async fn council_record_when(
    state: &Path,
    council_id: &TemporaryCouncilId,
    bound: Duration,
    ready: impl Fn(&TemporaryCouncilRecord) -> bool,
) -> Option<TemporaryCouncilRecord> {
    let store = SqliteTemporaryCouncilStore::open(&state.join("council.sqlite3")).unwrap();
    tokio::time::timeout(bound, async {
        loop {
            let record = store.load(council_id).await.unwrap().expect("the record");
            if ready(&record) {
                return record;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .ok()
}

/// A request of a temporary council whose one participant names no member
/// of the launch mob, so that a council that is admitted ends at its
/// seating and no exchange begins.
fn council_request(
    council_id: &TemporaryCouncilId,
    mob_of: &Path,
) -> meerkat_mob_mcp::TemporaryCouncilRequest {
    meerkat_mob_mcp::TemporaryCouncilRequest::new(
        council_id.clone(),
        council_mob_definition(council_id.temporary_mob_id().as_str()),
        vec![meerkat_mob_mcp::TemporaryCouncilParticipantSpec::new(
            0,
            "worker",
            definition(mob_of).id,
            AgentIdentity::from("no-such-member"),
            AgentIdentity::from("council-seat"),
            meerkat_mob::ProfileName::from("worker"),
        )],
        "This exchange never begins.",
        meerkat_mob_mcp::TemporaryCouncilBounds::relative(Duration::from_mins(2), 1, 4096),
        meerkat_mob_mcp::MergeBackPolicy::NoMerge,
    )
}

/// The record a coordinator that died in the middle of a council leaves:
/// opened and claimed by it, no result, a claim lease that has lapsed.
async fn write_interrupted_council(state: &Path, council_id: &TemporaryCouncilId) {
    use meerkat_mob::machines::temporary_council_lifecycle::{
        TemporaryCouncilLifecycleInput, TemporaryCouncilLifecycleMachineAuthority,
        TemporaryCouncilLifecycleMachineMutator,
    };
    let fingerprint = format!("tcf1:sha256:{council_id}");
    let mut authority = TemporaryCouncilLifecycleMachineAuthority::new();
    TemporaryCouncilLifecycleMachineMutator::apply(
        &mut authority,
        TemporaryCouncilLifecycleInput::Open {
            request_fingerprint: fingerprint.clone(),
        },
    )
    .unwrap();
    TemporaryCouncilLifecycleMachineMutator::apply(
        &mut authority,
        TemporaryCouncilLifecycleInput::Claim {
            claim_id: "the-coordinator-of-a-process-that-ended".to_string(),
            lease_expired: false,
        },
    )
    .unwrap();
    let created = chrono::Utc::now() - chrono::Duration::seconds(600);
    SqliteTemporaryCouncilStore::open(&state.join("council.sqlite3"))
        .unwrap()
        .insert_new(&TemporaryCouncilRecord {
            council_id: council_id.clone(),
            request_fingerprint: fingerprint,
            temporary_mob_id: council_id.temporary_mob_id(),
            temporary_mob_custody: Some(
                meerkat_mob::temporary_council::TemporaryCouncilMobCustody::NotCreated,
            ),
            deadline: created + chrono::Duration::seconds(1200),
            machine_state: authority.state().clone(),
            durability: meerkat_mob::temporary_council::TemporaryCouncilDurability::Durable,
            claim_lease_expires_at: created + chrono::Duration::seconds(120),
            participants: Vec::new(),
            exchanges: Vec::new(),
            result: None,
            cleanup: None,
            detached_job: None,
            convener: None,
            revision: 0,
            created_at: created,
            updated_at: created,
        })
        .await
        .unwrap();
}

/// A state directory an authoritative launch wrote and a shutdown left, with
/// an unfinished council in its council store.
async fn directory_with_an_unfinished_council() -> (tempfile::TempDir, TemporaryCouncilId) {
    let dir = tempfile::tempdir().unwrap();
    let first = launch(dir.path(), dir.path(), CompositionAuthority::Authoritative).await;
    shut_down_for_reopen(&first).await;
    drop(first);
    let council_id = TemporaryCouncilId::new("left-unfinished").unwrap();
    write_interrupted_council(dir.path(), &council_id).await;
    (dir, council_id)
}

/// The launch that speaks seals the unfinished council `council_id` of
/// `state` as interrupted.
async fn the_authoritative_launch_seals_it(state: &Path, council_id: &TemporaryCouncilId) {
    let authoritative = launch(state, state, CompositionAuthority::Authoritative).await;
    let sealed = council_record_when(state, council_id, AUTHORITATIVE_BOUND, |record| {
        record.result.is_some()
    })
    .await;
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    let sealed = sealed.expect("the launch that speaks seals the unfinished council");
    assert_eq!(
        sealed
            .result
            .as_ref()
            .map(|result| format!("{:?}", result.exit_reason)),
        Some("CoordinatorInterrupted".to_string()),
        "the council a process left unfinished is sealed as interrupted"
    );
}

/// A candidate launch over a store that holds an unfinished council leaves
/// the council as it is: it takes no claim and seals nothing, and the
/// directory holds what it held. The launch that speaks then seals it.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_seals_no_unfinished_council() {
    let (dir, council_id) = directory_with_an_unfinished_council().await;
    let before = state_census(dir.path());

    let candidate = launch(
        dir.path(),
        dir.path(),
        CompositionAuthority::NonAuthoritative,
    )
    .await;
    assert!(!candidate.speaks_for_composition());
    let sealed = council_record_when(dir.path(), &council_id, CANDIDATE_WATCH, |record| {
        record.result.is_some()
    })
    .await;
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = census_changes(&before, &state_census(dir.path()));

    if let Some(record) = sealed {
        panic!(
            "a candidate launch sealed the unfinished council as {:?} at revision {}; {} \
             entries of the state directory differ",
            record.result.map(|result| result.exit_reason),
            record.revision,
            changes.len()
        );
    }
    assert!(
        changes.is_empty(),
        "a candidate launch changed the state directory: {changes:#?}"
    );
    the_authoritative_launch_seals_it(dir.path(), &council_id).await;
}

/// The control of [`a_candidate_launch_seals_no_unfinished_council`]: over
/// the same directory a launch that speaks for the composition seals the
/// council.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_seals_an_unfinished_council() {
    let (dir, council_id) = directory_with_an_unfinished_council().await;
    the_authoritative_launch_seals_it(dir.path(), &council_id).await;
}

/// The job a detached council or a fork of these rows is bound to.
const JOB: &str = "job-owed-an-outcome";

/// A state directory an authoritative launch wrote and a shutdown left, with
/// a sealed council whose outcome is still owed to a member: a detached
/// council a host ran itself, bound to a job of the member `convener`, ended
/// at its seating and was sealed, and nothing in that process delivered its
/// outcome.
async fn directory_with_a_sealed_undelivered_council() -> (tempfile::TempDir, TemporaryCouncilId) {
    let dir = tempfile::tempdir().unwrap();
    let first = launch(dir.path(), dir.path(), CompositionAuthority::Authoritative).await;
    let convener = member_with_a_stored_session(&first, "convener").await;
    let council_id = TemporaryCouncilId::new("sealed-undelivered").unwrap();
    let state = first.mob_runtime().agent_mob_mcp_state().unwrap();
    let ran = state
        .temporary_council()
        .run_detached(
            council_request(&council_id, dir.path()),
            meerkat_mob::temporary_council::TemporaryCouncilJobBinding::new(JOB, convener),
        )
        .await;
    assert!(
        ran.is_ok(),
        "the detached council runs to its seal: {:?}",
        ran.as_ref().err().map(ToString::to_string)
    );
    drop(state);
    shut_down_for_reopen(&first).await;
    drop(first);
    let left = council_record(dir.path(), &council_id).await;
    assert!(left.result.is_some(), "the council is sealed");
    assert!(
        left.detached_job
            .as_ref()
            .is_some_and(|job| job.terminal.is_none() && job.settled_at.is_none()),
        "its outcome is recorded for no job and settled for none: {:?}",
        left.detached_job
    );
    (dir, council_id)
}

/// The launch that speaks delivers the outcome of the sealed council
/// `council_id` of `state` to the member it is owed to, once.
async fn the_authoritative_launch_delivers_it(state: &Path, council_id: &TemporaryCouncilId) {
    let authoritative = launch(state, state, CompositionAuthority::Authoritative).await;
    let settled = council_record_when(state, council_id, AUTHORITATIVE_BOUND, |record| {
        record
            .detached_job
            .as_ref()
            .is_some_and(|job| job.settled_at.is_some())
    })
    .await;
    let reached = reaches_a_session(state, JOB, AUTHORITATIVE_BOUND).await;
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    assert!(
        settled.is_some(),
        "the launch that speaks records the council's outcome for its job and settles it"
    );
    assert!(reached, "the outcome reaches the member it is owed to");
    assert_eq!(
        times_delivered(state, JOB),
        1,
        "the outcome is delivered once: {:?}",
        rows_holding(state, JOB)
    );
}

/// A candidate launch over a store that holds a sealed council whose
/// outcome is owed to a member delivers nothing: it records no outcome for
/// the job, queues no delivery, and the directory holds what it held. The
/// launch that speaks then delivers the outcome, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_delivers_no_sealed_council() {
    let (dir, council_id) = directory_with_a_sealed_undelivered_council().await;
    let before = state_census(dir.path());

    let candidate = launch(
        dir.path(),
        dir.path(),
        CompositionAuthority::NonAuthoritative,
    )
    .await;
    assert!(!candidate.speaks_for_composition());
    let taken_up = council_record_when(dir.path(), &council_id, CANDIDATE_WATCH, |record| {
        record
            .detached_job
            .as_ref()
            .is_some_and(|job| job.terminal.is_some() || job.settled_at.is_some())
    })
    .await;
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = census_changes(&before, &state_census(dir.path()));

    if let Some(record) = taken_up {
        panic!(
            "a candidate launch took up the sealed council's outcome: {:?}; {} entries of the \
             state directory differ, the first: {:#?}",
            record.detached_job,
            changes.len(),
            changes.iter().take(8).collect::<Vec<_>>()
        );
    }
    assert!(
        changes.is_empty(),
        "a candidate launch changed the state directory: {changes:#?}"
    );
    assert_eq!(times_delivered(dir.path(), JOB), 0);
    the_authoritative_launch_delivers_it(dir.path(), &council_id).await;
}

/// The control of [`a_candidate_launch_delivers_no_sealed_council`]: over
/// the same directory a launch that speaks for the composition delivers the
/// outcome, once.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_delivers_a_sealed_council() {
    let (dir, council_id) = directory_with_a_sealed_undelivered_council().await;
    the_authoritative_launch_delivers_it(dir.path(), &council_id).await;
}

/// How the directory a row's second launch runs over was left.
#[derive(Clone, Copy, Debug)]
enum Left {
    /// By a shutdown: its mob is stored stopped.
    Stopped,
    /// As a copy taken while its launch was up: its mob is stored running.
    Running,
}

/// A state directory with a detached fork whose child ended and whose
/// outcome nobody delivered: a host forked the member `forker` itself,
/// bound to a job of that member, and nothing in that process delivers for
/// such a call. The directory whose path names the mob, and the directory
/// the second launch runs over (a copy, where it was left running).
async fn directory_with_an_undelivered_fork(left: Left) -> (tempfile::TempDir, tempfile::TempDir) {
    let mob_of = tempfile::tempdir().unwrap();
    let first = launch(
        mob_of.path(),
        mob_of.path(),
        CompositionAuthority::Authoritative,
    )
    .await;
    let forker_session = member_with_a_stored_session(&first, "forker").await;
    let handle = first.mob_handle();
    let (_fork, run) = Box::pin(
        handle.fork_member_then_run_detached(
            &AgentIdentity::from("forker"),
            SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("worker"),
                AgentIdentity::from("fork-child"),
            )
            .with_initial_message(ContentInput::Text("the fork's one job".into())),
            None,
            "fork-result",
            4096,
            meerkat_core::DurableForkSourceAdmission::default(),
            None,
            Some(meerkat_mob::ForkJobBinding {
                job_id: JOB.to_string(),
                owner_session_id: forker_session,
                retained_work: None,
            }),
        ),
    )
    .await
    .expect("the fork is admitted");
    let ended = tokio::time::timeout(Duration::from_secs(30), run.outcome()).await;
    assert!(
        ended.is_ok_and(|outcome| outcome.is_some()),
        "the fork's child ends its one turn"
    );
    drop(handle);
    let state = tempfile::tempdir().unwrap();
    if matches!(left, Left::Running) {
        copy_live_state(mob_of.path(), state.path());
    }
    shut_down_for_reopen(&first).await;
    drop(first);
    if matches!(left, Left::Stopped) {
        copy_state(mob_of.path(), state.path());
    }
    (mob_of, state)
}

/// The launch that speaks delivers the fork's outcome in `state` to the
/// member that forked, once.
async fn the_authoritative_launch_delivers_the_fork(mob_of: &Path, state: &Path) {
    let authoritative = launch(mob_of, state, CompositionAuthority::Authoritative).await;
    let reached = reaches_a_session(state, JOB, AUTHORITATIVE_BOUND).await;
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    assert!(
        reached,
        "the fork's outcome reaches the member that forked: {:?}",
        rows_holding(state, JOB)
    );
    assert_eq!(
        times_delivered(state, JOB),
        1,
        "the fork's outcome is delivered once: {:?}",
        rows_holding(state, JOB)
    );
}

/// A candidate launch over a directory left as `left` with an undelivered
/// fork outcome delivers nothing: it commits no end of the job to the mob's
/// journal, queues no delivery, and the directory holds what it held. The
/// launch that speaks then delivers the outcome, once.
async fn a_candidate_delivers_no_fork_outcome(left: Left) {
    let (mob_of, state) = directory_with_an_undelivered_fork(left).await;
    let before = state_census(state.path());
    let held_before = rows_holding(state.path(), JOB);

    let candidate = launch(
        mob_of.path(),
        state.path(),
        CompositionAuthority::NonAuthoritative,
    )
    .await;
    assert!(!candidate.speaks_for_composition());
    tokio::time::sleep(CANDIDATE_WATCH).await;
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = census_changes(&before, &state_census(state.path()));

    assert!(
        changes.is_empty(),
        "{left:?}: a candidate launch changed the state directory; the rows that hold the job \
         were {held_before:?} and are {:?}; {} entries differ, the first: {:#?}",
        rows_holding(state.path(), JOB),
        changes.len(),
        changes.iter().take(8).collect::<Vec<_>>()
    );
    the_authoritative_launch_delivers_the_fork(mob_of.path(), state.path()).await;
}

/// A candidate launch delivers no fork outcome in a mob that a shutdown
/// stopped.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_delivers_no_fork_outcome_in_a_mob_left_stopped() {
    a_candidate_delivers_no_fork_outcome(Left::Stopped).await;
}

/// A candidate launch delivers no fork outcome in a mob that was left
/// running: the store of a process that was killed, or a copy of a live
/// state directory.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_delivers_no_fork_outcome_in_a_mob_left_running() {
    a_candidate_delivers_no_fork_outcome(Left::Running).await;
}

/// The control of the fork rows: over a directory left by a shutdown, a
/// launch that speaks for the composition delivers the fork's outcome,
/// once.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_delivers_a_fork_outcome() {
    let (mob_of, state) = directory_with_an_undelivered_fork(Left::Stopped).await;
    the_authoritative_launch_delivers_the_fork(mob_of.path(), state.path()).await;
}

/// A mob store file under the child mob root of `state` that holds no mob,
/// as a create that ended before its first event leaves one. The sweep over
/// the dormant stores of a launch that speaks removes such a file.
fn empty_child_mob_store(state: &Path) -> std::path::PathBuf {
    let root = state.join("mobs");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("mob--left-empty.db");
    drop(meerkat_mob::MobStorage::persistent(&path).unwrap());
    path
}

/// A state directory an authoritative launch wrote and a shutdown left, with
/// an empty mob store under its child mob root. The directory and the
/// store's file.
async fn directory_with_an_empty_mob_store() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let first = launch(dir.path(), dir.path(), CompositionAuthority::Authoritative).await;
    shut_down_for_reopen(&first).await;
    drop(first);
    let store = empty_child_mob_store(dir.path());
    (dir, store)
}

/// The launch that speaks sweeps the empty mob store `store` of `state`.
async fn the_authoritative_launch_sweeps_it(state: &Path, store: &Path) {
    let authoritative = launch(state, state, CompositionAuthority::Authoritative).await;
    let deadline = std::time::Instant::now() + AUTHORITATIVE_BOUND;
    while store.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    assert!(
        !store.exists(),
        "the launch that speaks sweeps the empty mob store"
    );
}

/// A candidate launch sweeps no dormant mob store: an empty store under the
/// child mob root stays as it was found, and the directory holds what it
/// held. The launch that speaks then sweeps it.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_sweeps_no_empty_mob_store() {
    let (dir, store) = directory_with_an_empty_mob_store().await;
    let before = state_census(dir.path());

    let candidate = launch(
        dir.path(),
        dir.path(),
        CompositionAuthority::NonAuthoritative,
    )
    .await;
    assert!(!candidate.speaks_for_composition());
    tokio::time::sleep(CANDIDATE_WATCH).await;
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = census_changes(&before, &state_census(dir.path()));

    assert!(
        store.exists(),
        "a candidate launch swept the empty mob store; {} entries of the state directory differ",
        changes.len()
    );
    assert!(
        changes.is_empty(),
        "a candidate launch changed the state directory: {changes:#?}"
    );
    the_authoritative_launch_sweeps_it(dir.path(), &store).await;
}

/// The control of [`a_candidate_launch_sweeps_no_empty_mob_store`]: over
/// the same directory a launch that speaks for the composition sweeps the
/// empty store.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_sweeps_an_empty_mob_store() {
    let (dir, store) = directory_with_an_empty_mob_store().await;
    the_authoritative_launch_sweeps_it(dir.path(), &store).await;
}

/// A temporary council that a host starts itself on a candidate launch is
/// refused at its admission, in the candidate launch's words: no record of
/// it is written, no mob of it is created, and the directory holds what it
/// held.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_admits_no_council_of_a_host() {
    let dir = tempfile::tempdir().unwrap();
    let first = launch(dir.path(), dir.path(), CompositionAuthority::Authoritative).await;
    shut_down_for_reopen(&first).await;
    drop(first);
    let before = state_census(dir.path());

    let candidate = launch(
        dir.path(),
        dir.path(),
        CompositionAuthority::NonAuthoritative,
    )
    .await;
    assert!(!candidate.speaks_for_composition());
    let council_id = TemporaryCouncilId::new("a-hosts-council").unwrap();
    let state = candidate.mob_runtime().agent_mob_mcp_state().unwrap();
    let ran = state
        .temporary_council()
        .run(council_request(&council_id, dir.path()).process_bound())
        .await
        .map(|outcome| format!("{:?}", outcome.result.exit_reason));
    drop(state);
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = census_changes(&before, &state_census(dir.path()));

    match ran {
        Ok(ended) => panic!(
            "a candidate launch admitted a host's council, which ended as {ended}; {} entries \
             of the state directory differ: {changes:#?}",
            changes.len()
        ),
        Err(refused) => assert!(
            refused
                .to_string()
                .contains("a candidate launch records no temporary council"),
            "the refusal names the candidate launch: {refused}"
        ),
    }
    assert!(
        changes.is_empty(),
        "a candidate launch changed the state directory: {changes:#?}"
    );
}

/// The control of [`a_candidate_launch_admits_no_council_of_a_host`]: a
/// launch that speaks for the composition admits the same council, which
/// ends at its seating, and its record is written.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_admits_a_council_of_a_host() {
    let dir = tempfile::tempdir().unwrap();
    let authoritative = launch(dir.path(), dir.path(), CompositionAuthority::Authoritative).await;
    let council_id = TemporaryCouncilId::new("a-hosts-council").unwrap();
    let state = authoritative.mob_runtime().agent_mob_mcp_state().unwrap();
    let ran = state
        .temporary_council()
        .run(council_request(&council_id, dir.path()).process_bound())
        .await;
    drop(state);
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);

    assert!(
        ran.is_ok(),
        "a launch that speaks admits a host's council: {:?}",
        ran.as_ref().err().map(ToString::to_string)
    );
    assert!(
        council_record(dir.path(), &council_id)
            .await
            .result
            .is_some(),
        "the council's record is written and sealed"
    );
}

/// The child mob of the identity rows, and the identity its planted intent
/// row names.
const CHILD_WITH_AN_INTENT: &str = "child-with-an-intent";
const PLANTED_IDENTITY: &str = "planted-identity";

/// The store file of the child mob [`CHILD_WITH_AN_INTENT`] under `state`.
fn child_store_file(state: &Path) -> std::path::PathBuf {
    fn files(directory: &Path, found: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files(&path, found);
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(CHILD_WITH_AN_INTENT) && name.ends_with(".db"))
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    files(state, &mut found);
    assert_eq!(
        found.len(),
        1,
        "one store file is named for the child mob: {found:?}"
    );
    found.remove(0)
}

/// How many rows of the identity table `table` the child's store holds for
/// the child mob.
fn child_identity_rows(store: &Path, table: &str) -> i64 {
    rusqlite::Connection::open(store)
        .unwrap()
        .query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE mob_id = ?1"),
            [CHILD_WITH_AN_INTENT],
            |row| row.get(0),
        )
        .unwrap()
}

/// A state directory a launch that speaks wrote and a shutdown left: a
/// child mob that a member's session created, with one member of its own,
/// and in the child's store an identity intent row whose record no build
/// reads, as another process may have left one. The directory and the
/// child's store file.
async fn directory_with_a_child_mob_and_an_intent_row() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let first = launch(dir.path(), dir.path(), CompositionAuthority::Authoritative).await;
    let owner = member_with_a_stored_session(&first, "owner").await;
    let state = first.mob_runtime().agent_mob_mcp_state().unwrap();
    let child = state
        .mob_create_definition_with_owner_bridge_session(
            council_mob_definition(CHILD_WITH_AN_INTENT),
            owner,
            true,
            false,
        )
        .await
        .unwrap();
    let handle = state.handle_for(&child).await.expect("the child's handle");
    Box::pin(handle.spawn_spec(SpawnMemberSpec::new("worker", "child-member")))
        .await
        .expect("the child's member is seated");
    drop(handle);
    drop(state);
    shut_down_for_reopen(&first).await;
    drop(first);

    let store = child_store_file(dir.path());
    assert_eq!(child_identity_rows(&store, "mob_identity_statuses"), 0);
    let planted = rusqlite::Connection::open(&store)
        .unwrap()
        .execute(
            "INSERT INTO mob_identity_intents \
             (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json) \
             VALUES (?1, ?2, NULL, NULL, NULL, ?3)",
            rusqlite::params![
                CHILD_WITH_AN_INTENT,
                PLANTED_IDENTITY,
                b"not an intent row".to_vec()
            ],
        )
        .unwrap();
    assert_eq!(planted, 1);
    (dir, store)
}

/// A second launch of `authority` looks the child mob up and is left up for
/// [`CANDIDATE_WATCH`]: whether the lookup loaded the child, the identity
/// status rows the child's store holds afterwards, and what differs in the
/// directory.
async fn second_launch_looks_the_child_up(
    dir: &Path,
    store: &Path,
    authority: CompositionAuthority,
) -> (String, i64, Vec<String>) {
    let before = state_census(dir);
    let again = launch(dir, dir, authority).await;
    let state = again.mob_runtime().agent_mob_mcp_state().unwrap();
    let child = meerkat_mob::MobId::from(CHILD_WITH_AN_INTENT.to_string());
    let looked_up = match state.handle_for(&child).await {
        Ok(handle) => format!(
            "loaded with {} member(s)",
            handle.list_members_including_retiring().await.len()
        ),
        Err(error) => format!("not loaded: {error}"),
    };
    tokio::time::sleep(CANDIDATE_WATCH).await;
    drop(state);
    shut_down_for_reopen(&again).await;
    drop(again);
    let changes = census_changes(&before, &state_census(dir));
    (
        looked_up,
        child_identity_rows(store, "mob_identity_statuses"),
        changes,
    )
}

/// A mob that a member's session created is built by the mob set itself. A
/// candidate launch that loads such a mob builds it as a candidate's: its
/// actor reconciles no identity intent, so the intent row another process
/// left in the child's store gets no status row, and the directory holds
/// what it held.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_reconciles_no_identity_intent_of_a_child_mob() {
    let (dir, store) = directory_with_a_child_mob_and_an_intent_row().await;
    let (looked_up, statuses, changes) = second_launch_looks_the_child_up(
        dir.path(),
        &store,
        CompositionAuthority::NonAuthoritative,
    )
    .await;
    assert!(
        looked_up.starts_with("loaded"),
        "the candidate launch loads the child: {looked_up}"
    );
    assert!(
        statuses == 0 && changes.is_empty(),
        "a candidate launch's load of a child mob left {statuses} identity status row(s) in the \
         child's store and {} differing entries of the state directory, the first: {:#?}",
        changes.len(),
        changes.iter().take(8).collect::<Vec<_>>()
    );
}

/// The control of the identity row: a launch that speaks loads the child,
/// and the child's actor records the intent row it cannot read as a status
/// row.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_reconciles_the_identity_intent_of_a_child_mob() {
    let (dir, store) = directory_with_a_child_mob_and_an_intent_row().await;
    let (looked_up, statuses, changes) =
        second_launch_looks_the_child_up(dir.path(), &store, CompositionAuthority::Authoritative)
            .await;
    assert!(
        looked_up.starts_with("loaded"),
        "the launch that speaks loads the child: {looked_up}"
    );
    assert_eq!(
        statuses,
        1,
        "the child's actor records the row it cannot read ({} entries of the state directory \
         differ)",
        changes.len()
    );
}
