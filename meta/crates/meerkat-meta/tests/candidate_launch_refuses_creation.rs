//! A candidate launch creates no mob and spawns no member.
//!
//! A launch that does not speak for the composition of its mob storage
//! certifies that composition without acting for it. A mob create, a member
//! spawn, a rediscover, a whole-mob reconcile and a member fork are acting,
//! whoever asks: a candidate launch refuses them before anything of the mob
//! or the member exists, and does not ask its discovery at its own start.
//!
//! These rows run with no tool bundle registered, so nothing but the launch's
//! own authority decides. `extension_state.rs` runs the same creates with a
//! registered bundle.
//!
//! The directory a candidate of these rows runs over was left in one of two
//! ways ([`Left`]): by a shutdown, which stops the mob, or as a copy taken
//! while its launch was up, which is what a killed process leaves and what a
//! rehearsal over a copy of a live directory finds. The mob of the second is
//! stored running.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use meerkat_core::types::{ContentInput, HandlingMode};
use meerkat_meta::fork::ForkMemberError;
use meerkat_meta::mob_composition_manifest::CompositionAuthority;
use meerkat_meta::{
    AgentDiscoverySpec, Discovery, MobBootstrapOptions, MobBootstrapSpec, UnifiedRuntime,
    UnifiedRuntimeReconcileError,
};
use meerkat_mob::{AgentIdentity, MobDefinition, MobError, MobId, SpawnMemberSpec};
use meerkat_mob_mcp::MobMcpState;
use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[path = "support/directory_census.rs"]
mod directory_census;
use directory_census::{census_changes, state_census};

#[path = "support/reopen_in_process.rs"]
mod reopen_in_process;
use reopen_in_process::shut_down_for_reopen;

/// Every file under `directory`, by its path from `root`, with its size and
/// modification time; `None` when the directory changed under the reading.
fn listing(
    root: &Path,
    directory: &Path,
    found: &mut BTreeMap<String, (u64, std::time::SystemTime)>,
) -> Option<()> {
    for entry in std::fs::read_dir(directory).ok()? {
        let entry = entry.ok()?;
        let kind = entry.file_type().ok()?;
        if kind.is_dir() {
            listing(root, &entry.path(), found)?;
        } else if kind.is_file() {
            let metadata = entry.metadata().ok()?;
            found.insert(
                entry
                    .path()
                    .strip_prefix(root)
                    .ok()?
                    .to_string_lossy()
                    .into_owned(),
                (metadata.len(), metadata.modified().ok()?),
            );
        }
    }
    Some(())
}

/// Copy `from` to `to`, file by file; an error when a file went away.
fn copy_files(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_files(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Copy a whole state directory while its launch is up. The launch makes and
/// removes files of its own accord (a store's `-wal` and `-shm` files most
/// of all), so the copy is taken again until the directory is the same
/// before and after it: every file under its name with its size and its
/// modification time.
fn copy_live_state(from: &Path, to: &Path) {
    for _ in 0..400 {
        let mut before = BTreeMap::new();
        let held_still = listing(from, from, &mut before).is_some() && {
            let _ = std::fs::remove_dir_all(to);
            let copied = copy_files(from, to).is_ok();
            let mut after = BTreeMap::new();
            copied && listing(from, from, &mut after).is_some() && before == after
        };
        if held_still {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!(
        "the state directory {} did not hold still for a copy",
        from.display()
    );
}

/// The launch mob's definition, under an id of the directory `mob_of`.
fn definition(mob_of: &Path) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        "[mob]\nid = \"candidate-creates-{}\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
         runtime_mode = \"turn_driven\"\nexternal_addressable = true\n\
         [profiles.worker.tools]\ncomms = true\n",
        uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            mob_of.as_os_str().as_encoded_bytes()
        )
    ))
    .unwrap()
}

/// A child mob definition under `mob_id`, as an agent's `mob_create` passes
/// one.
fn child_definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
         runtime_mode = \"turn_driven\"\n[profiles.worker.tools]\ncomms = true\n"
    ))
    .unwrap()
}

/// A host's discovery that names one member and counts how often it was
/// asked.
struct OneMember {
    asked: Arc<AtomicUsize>,
}

impl Discovery for OneMember {
    fn discover(
        &self,
        _context: serde_json::Value,
    ) -> Pin<Box<dyn Future<Output = Vec<AgentDiscoverySpec>> + Send + '_>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            vec![AgentDiscoverySpec {
                profile: "worker".into(),
                meerkat_id: "candidate-discovered".into(),
                labels: None,
                context: None,
                additional_instructions: Vec::new(),
                resume_session_id: None,
            }]
        })
    }
}

/// Whether a launch of these rows has a discovery ([`OneMember`]), and the
/// count the discovery adds to each time it is asked.
#[derive(Clone, Copy)]
enum Discovers<'a> {
    Nothing,
    OneMember(&'a Arc<AtomicUsize>),
}

/// A runtime over the state directory `state` whose launch supplies its own
/// mob spec of the given composition authority, with no tool bundle
/// registered. The mob is the one of the directory `mob_of`: the state
/// directory itself, or the directory `state` is a copy of. A launch that
/// does not start answers why.
async fn launch(
    mob_of: &Path,
    state: &Path,
    authority: CompositionAuthority,
    discovers: Discovers<'_>,
) -> Result<UnifiedRuntime, String> {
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
    let mut builder = UnifiedRuntime::builder()
        .mob_spec(spec)
        .module_config(meerkat_meta::MetaConfig {
            modules: vec![],
            discovery: meerkat_meta::DiscoverySpec {
                namespace: "candidate-refuses-creation".into(),
                modules: vec![],
            },
            pre_spawn: vec![],
        })
        .timeout(Duration::from_secs(10))
        .persistent_state(state);
    if let Discovers::OneMember(asked) = discovers {
        builder = builder.discovery(OneMember {
            asked: Arc::clone(asked),
        });
    }
    Box::pin(builder.build())
        .await
        .map_err(|refused| format!("{refused:?}"))
}

/// How the directory a row's second launch runs over was left.
#[derive(Clone, Copy, Debug)]
enum Left {
    /// By a shutdown: its mob is stored stopped. A launch that speaks for
    /// the composition resumes it; a candidate launch leaves it stopped.
    Stopped,
    /// As a copy taken while its launch was up: its mob is stored running.
    Running,
}

/// A state directory an authoritative launch with no discovery wrote.
struct Directory {
    /// The directory whose path names the mob.
    mob_of: tempfile::TempDir,
    /// The copy the second launch runs over, where the directory was left
    /// running.
    copy: Option<tempfile::TempDir>,
    /// What the directory held before the second launch.
    before: BTreeMap<String, String>,
}

impl Directory {
    async fn left(left: Left) -> Self {
        Self::written(left, None).await
    }

    /// As [`Self::left`], by a launch that had spawned the member
    /// [`STORED`] and run one turn of it before the directory was left.
    async fn left_with_a_member(left: Left) -> Self {
        Self::written(left, Some(STORED)).await
    }

    async fn written(left: Left, member: Option<&str>) -> Self {
        let mob_of = tempfile::tempdir().unwrap();
        let first = launch(
            mob_of.path(),
            mob_of.path(),
            CompositionAuthority::Authoritative,
            Discovers::Nothing,
        )
        .await
        .unwrap();
        if let Some(member) = member {
            first.spawn(worker(member)).await.unwrap();
            assert_eq!(
                first_turn_runs(&first, member).await,
                "its first turn ran to its end"
            );
        }
        let copy = match left {
            Left::Stopped => None,
            Left::Running => {
                let copy = tempfile::tempdir().unwrap();
                copy_live_state(mob_of.path(), copy.path());
                Some(copy)
            }
        };
        shut_down_for_reopen(&first).await;
        drop(first);
        let mut directory = Self {
            mob_of,
            copy,
            before: BTreeMap::new(),
        };
        directory.before = state_census(directory.state());
        directory
    }

    /// The directory the second launch runs over.
    fn state(&self) -> &Path {
        self.copy
            .as_ref()
            .map_or(self.mob_of.path(), tempfile::TempDir::path)
    }

    /// The second launch, of `authority`.
    async fn launch(
        &self,
        authority: CompositionAuthority,
        discovers: Discovers<'_>,
    ) -> Result<UnifiedRuntime, String> {
        launch(self.mob_of.path(), self.state(), authority, discovers).await
    }

    /// What differs in the directory since before the second launch.
    fn changes(&self) -> Vec<String> {
        census_changes(&self.before, &state_census(self.state()))
    }
}

/// The three creates a mob-tool state runs, each named: the host's own (no
/// owner session), one for a session as an agent's `mob_create` runs it, and
/// the implicit mob of a session's delegation.
async fn every_create(state: &MobMcpState) -> Vec<(&'static str, Result<MobId, MobError>)> {
    let by_the_host = state
        .mob_create_definition(child_definition("candidate-host-child"))
        .await;
    let for_a_session = state
        .mob_create_definition_with_owner_bridge_session(
            child_definition("candidate-session-child"),
            meerkat_core::SessionId::new(),
            true,
            false,
        )
        .await;
    let implicit = state
        .get_or_create_implicit_mob_for_bridge_session(
            &meerkat_core::SessionId::new().to_string(),
            "gpt-5.5",
        )
        .await;
    vec![
        ("the host's create", by_the_host),
        ("a create for a session", for_a_session),
        ("the implicit mob of a delegation", implicit),
    ]
}

/// A candidate launch creates no mob, whoever asks. Over a directory an
/// authoritative launch wrote, each create through the agent mob-tool state
/// is refused with the mob tools' typed create refusal in the candidate
/// launch's words, and the directory holds what it held: no mob store, no
/// record of the create.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_refuses_every_mob_create() {
    let directory = Directory::left(Left::Stopped).await;

    let candidate = directory
        .launch(CompositionAuthority::NonAuthoritative, Discovers::Nothing)
        .await
        .unwrap();
    assert!(!candidate.speaks_for_composition());
    let state = candidate
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the runtime composes the agent mob-tool state");
    let creates = every_create(&state).await;
    drop(state);
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = directory.changes();

    for (create, outcome) in creates {
        let refused = match outcome {
            Ok(created) => panic!("{create}: a candidate launch made the mob {created}"),
            Err(refused) => refused,
        };
        assert!(
            MobMcpState::is_create_refusal(&refused),
            "{create}: {refused}"
        );
        assert!(
            refused
                .to_string()
                .contains("a candidate launch creates no mob"),
            "{create}: {refused}"
        );
    }
    assert!(
        changes.is_empty(),
        "a candidate launch changed the state directory: {changes:#?}"
    );
}

/// The control of [`a_candidate_launch_refuses_every_mob_create`]: over the
/// same directory, a launch that speaks for the composition admits the same
/// three creates, and the directory comparison sees the mobs' stores.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_admits_the_same_creates() {
    let directory = Directory::left(Left::Stopped).await;

    let authoritative = directory
        .launch(CompositionAuthority::Authoritative, Discovers::Nothing)
        .await
        .unwrap();
    assert!(authoritative.speaks_for_composition());
    let state = authoritative
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the runtime composes the agent mob-tool state");
    let creates = every_create(&state).await;
    drop(state);
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    let changes = directory.changes();

    for (create, outcome) in creates {
        if let Err(refused) = outcome {
            panic!("{create}: an authoritative launch refused it: {refused}");
        }
    }
    assert!(
        changes
            .iter()
            .any(|change| change.starts_with("made: mobs/")),
        "the comparison sees the stores of the mobs the launch made: {changes:#?}"
    );
}

/// A member a host spawns in these rows.
fn worker(name: &str) -> SpawnMemberSpec {
    SpawnMemberSpec::host_root("worker", AgentIdentity::from(name))
}

/// Whether the member `name` of `runtime` takes a turn: one input, and the
/// turn's end within a bound.
async fn first_turn_runs(runtime: &UnifiedRuntime, name: &str) -> String {
    let admission = match runtime
        .start_member_turn(
            name,
            ContentInput::Text("probe".into()),
            HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await
    {
        Ok(admission) => admission,
        Err(refused) => return format!("its first turn was not admitted: {refused}"),
    };
    match tokio::time::timeout(Duration::from_secs(30), admission.turn.wait()).await {
        Ok(Ok(_)) => "its first turn ran to its end".into(),
        Ok(Err(failed)) => format!("its first turn started and failed: {failed:?}"),
        Err(_) => "its first turn was admitted and did not end within 30 seconds".into(),
    }
}

/// A candidate launch over a directory left as `left` refuses a host's own
/// spawn through the runtime, of one member and of a list, in the candidate
/// launch's words before anything of the member exists: no member is
/// journalled, no session is made, and the directory holds what it held. A
/// spawn of an empty list spawns nothing and is answered as on any launch.
async fn a_candidate_refuses_a_member_spawn(left: Left) {
    let directory = Directory::left(left).await;

    let candidate = directory
        .launch(CompositionAuthority::NonAuthoritative, Discovers::Nothing)
        .await
        .unwrap();
    assert!(!candidate.speaks_for_composition());
    let one = candidate
        .spawn(worker("candidate-spawned"))
        .await
        .map(|member| format!("the member {:?}", member.agent_identity));
    let many = candidate
        .spawn_many(vec![worker("candidate-spawned-in-a-list")])
        .await
        .map(|members| format!("{} member of a list", members.len()));
    let none = candidate.spawn_many(Vec::new()).await;
    // What a spawn that was admitted then allows, for the failure's words.
    let then = match &one {
        Ok(_) => first_turn_runs(&candidate, "candidate-spawned").await,
        Err(_) => String::new(),
    };
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = directory.changes();

    for (spawn, outcome) in [("a spawn", one), ("a spawn of a list", many)] {
        let refused = match outcome {
            Ok(spawned) => panic!(
                "{left:?}, {spawn}: a candidate launch spawned {spawned}; {then}; {} entries of \
                 the state directory differ, the first: {:#?}",
                changes.len(),
                changes.iter().take(8).collect::<Vec<_>>()
            ),
            Err(refused) => refused,
        };
        assert!(
            refused.is_candidate_launch_refusal(),
            "{left:?}, {spawn}: {refused}"
        );
        assert!(
            refused
                .to_string()
                .contains("a candidate launch spawns no member"),
            "{left:?}, {spawn}: {refused}"
        );
    }
    assert!(
        none.is_ok_and(|members| members.is_empty()),
        "{left:?}: a spawn of an empty list is answered with no member"
    );
    assert!(
        changes.is_empty(),
        "{left:?}: a candidate launch changed the state directory: {changes:#?}"
    );
}

/// A candidate launch spawns no member into a mob that was left running:
/// the store of a process that was killed, or a copy of a live state
/// directory.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_refuses_a_member_spawn_in_a_mob_left_running() {
    a_candidate_refuses_a_member_spawn(Left::Running).await;
}

/// A candidate launch spawns no member into a mob that a shutdown stopped,
/// and says so itself: the refusal is the candidate launch's, before the
/// mob is asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_refuses_a_member_spawn_in_a_mob_left_stopped() {
    a_candidate_refuses_a_member_spawn(Left::Stopped).await;
}

/// The control of the spawn rows: over a directory left by a shutdown, a
/// launch that speaks for the composition spawns the member, the member
/// takes a turn, and the directory comparison sees it.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_spawns_the_member() {
    let directory = Directory::left(Left::Stopped).await;

    let authoritative = directory
        .launch(CompositionAuthority::Authoritative, Discovers::Nothing)
        .await
        .unwrap();
    let spawned = authoritative.spawn(worker("candidate-spawned")).await;
    let then = match &spawned {
        Ok(_) => first_turn_runs(&authoritative, "candidate-spawned").await,
        Err(_) => String::new(),
    };
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    let changes = directory.changes();

    if let Err(refused) = spawned {
        panic!("an authoritative launch refused the spawn: {refused}");
    }
    assert_eq!(then, "its first turn ran to its end");
    assert!(
        !changes.is_empty(),
        "the comparison sees what the spawn and the turn wrote"
    );
}

/// The member the directories of the reconcile and fork rows store.
const STORED: &str = "stored";

/// The members the mob of `runtime` lists, retiring ones included.
async fn roster(runtime: &UnifiedRuntime) -> Vec<String> {
    let mut members = runtime
        .mob_handle()
        .list_members_including_retiring()
        .await
        .into_iter()
        .map(|member| member.agent_identity.as_str().to_string())
        .collect::<Vec<_>>();
    members.sort();
    members
}

/// Whether `member` leaves the roster of `runtime` within a bound.
async fn leaves_the_roster(runtime: &UnifiedRuntime, member: &str) -> bool {
    for _ in 0..300 {
        if !roster(runtime).await.iter().any(|listed| listed == member) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// A candidate launch over a directory left as `left`, whose mob stores a
/// member, refuses a host's whole-mob reconcile in the candidate launch's
/// words before the member step: toward a list that names a new member,
/// which a reconcile spawns, and toward an empty list, which retires the
/// stored member. The roster is the one the launch found, and the directory
/// holds what it held.
async fn a_candidate_refuses_a_reconcile(left: Left) {
    let directory = Directory::left_with_a_member(left).await;

    let candidate = directory
        .launch(CompositionAuthority::NonAuthoritative, Discovers::Nothing)
        .await
        .unwrap();
    assert!(!candidate.speaks_for_composition());
    let found = roster(&candidate).await;
    let toward_a_new_member = candidate
        .reconcile(vec![worker(STORED), worker("candidate-reconciled")])
        .await
        .map(|report| format!("{:?}", report.mob));
    let toward_no_member = candidate
        .reconcile(Vec::new())
        .await
        .map(|report| format!("{:?}", report.mob));
    let left_with = roster(&candidate).await;
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = directory.changes();

    for (reconcile, outcome) in [
        ("a reconcile toward a new member", toward_a_new_member),
        ("a reconcile toward no member", toward_no_member),
    ] {
        let refused = match outcome {
            Ok(reconciled) => panic!(
                "{left:?}, {reconcile}: a candidate launch reconciled its mob: {reconciled}; the \
                 roster was {found:?} and is {left_with:?}; {} entries of the state directory \
                 differ, the first: {:#?}",
                changes.len(),
                changes.iter().take(8).collect::<Vec<_>>()
            ),
            Err(refused) => refused,
        };
        assert!(
            matches!(
                &refused,
                UnifiedRuntimeReconcileError::Mob(refusal) if refusal.is_candidate_launch_refusal()
            ),
            "{left:?}, {reconcile}: {refused}"
        );
        assert!(
            refused
                .to_string()
                .contains("a candidate launch reconciles no mob"),
            "{left:?}, {reconcile}: {refused}"
        );
    }
    assert_eq!(
        found,
        [STORED],
        "{left:?}: the launch lists its stored member"
    );
    assert_eq!(
        found, left_with,
        "{left:?}: the roster of a candidate launch's mob changed"
    );
    assert!(
        changes.is_empty(),
        "{left:?}: a candidate launch changed the state directory: {changes:#?}"
    );
}

/// A candidate launch reconciles no mob that was left running: the store of
/// a process that was killed, or a copy of a live state directory. Such a
/// mob would spawn the member a list adds and retire the stored one a list
/// leaves out.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_refuses_a_reconcile_in_a_mob_left_running() {
    a_candidate_refuses_a_reconcile(Left::Running).await;
}

/// A candidate launch reconciles no mob that a shutdown stopped, and says
/// so itself: the refusal is the candidate launch's, before the mob is
/// asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_refuses_a_reconcile_in_a_mob_left_stopped() {
    a_candidate_refuses_a_reconcile(Left::Stopped).await;
}

/// The control of the reconcile rows: over a directory left by a shutdown, a
/// launch that speaks for the composition reconciles its mob toward each
/// list. It spawns the member the first list adds, which takes a turn, and
/// retires the stored member the second list leaves out; the directory
/// comparison sees it.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_reconciles_its_mob() {
    let directory = Directory::left_with_a_member(Left::Stopped).await;

    let authoritative = directory
        .launch(CompositionAuthority::Authoritative, Discovers::Nothing)
        .await
        .unwrap();
    let toward_a_new_member = authoritative
        .reconcile(vec![worker(STORED), worker("candidate-reconciled")])
        .await
        .map(|report| format!("{:?}", report.mob));
    let with_the_new_member = roster(&authoritative).await;
    let then = match &toward_a_new_member {
        Ok(_) => first_turn_runs(&authoritative, "candidate-reconciled").await,
        Err(_) => String::new(),
    };
    let toward_the_new_member_alone = authoritative
        .reconcile(vec![worker("candidate-reconciled")])
        .await
        .map(|report| format!("{:?}", report.mob));
    let retired = leaves_the_roster(&authoritative, STORED).await;
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    let changes = directory.changes();

    if let Err(refused) = toward_a_new_member {
        panic!("an authoritative launch refused the reconcile: {refused}");
    }
    assert_eq!(with_the_new_member, ["candidate-reconciled", STORED]);
    assert_eq!(then, "its first turn ran to its end");
    if let Err(refused) = toward_the_new_member_alone {
        panic!("an authoritative launch refused the second reconcile: {refused}");
    }
    assert!(retired, "the second reconcile retires the stored member");
    assert!(
        !changes.is_empty(),
        "the comparison sees what the reconciles and the turn wrote"
    );
}

/// A candidate launch over a directory left as `left`, whose mob stores a
/// member with one turn in its transcript, refuses a host's fork of that
/// member in the candidate launch's words before the durable child session,
/// which a fork commits ahead of the child's seat, exists: the roster is
/// the one the launch found, and the directory holds what it held.
async fn a_candidate_refuses_a_member_fork(left: Left) {
    let directory = Directory::left_with_a_member(left).await;

    let candidate = directory
        .launch(CompositionAuthority::NonAuthoritative, Discovers::Nothing)
        .await
        .unwrap();
    assert!(!candidate.speaks_for_composition());
    let found = roster(&candidate).await;
    let forked = candidate
        .fork_member(STORED, worker("candidate-forked"), None)
        .await
        .map(|outcome| format!("the member {:?}", outcome.member_alias));
    let left_with = roster(&candidate).await;
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = directory.changes();

    let refused = match forked {
        Ok(forked) => panic!(
            "{left:?}: a candidate launch forked {forked}; the roster was {found:?} and is \
             {left_with:?}; {} entries of the state directory differ, the first: {:#?}",
            changes.len(),
            changes.iter().take(8).collect::<Vec<_>>()
        ),
        Err(refused) => refused,
    };
    // The refusal as a host that matches on the error meets it: a session
    // failure whose structured data names the kind.
    assert!(
        matches!(
            &refused,
            ForkMemberError::Mob(MobError::SessionError(
                meerkat_core::service::SessionError::FailedWithData { data, .. }
            )) if data.get("kind").and_then(serde_json::Value::as_str) == Some("candidate_launch")
        ),
        "{left:?}: {refused:?}; {} entries of the state directory differ, the first: {:#?}",
        changes.len(),
        changes.iter().take(8).collect::<Vec<_>>()
    );
    assert!(
        refused.is_candidate_launch_refusal(),
        "{left:?}: {refused:?}"
    );
    assert!(
        refused
            .to_string()
            .contains("a candidate launch forks no member"),
        "{left:?}: {refused}"
    );
    assert!(
        !refused.committed_fork_is_recoverable(),
        "{left:?}: the refusal leaves no committed fork session to resume"
    );
    assert_eq!(
        found,
        [STORED],
        "{left:?}: the launch lists its stored member"
    );
    assert_eq!(
        found, left_with,
        "{left:?}: the roster of a candidate launch's mob changed"
    );
    assert!(
        changes.is_empty(),
        "{left:?}: a candidate launch changed the state directory: {changes:#?}"
    );
}

/// A candidate launch forks no member of a mob that was left running: the
/// store of a process that was killed, or a copy of a live state directory.
/// Such a mob would seat the child.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_refuses_a_member_fork_in_a_mob_left_running() {
    a_candidate_refuses_a_member_fork(Left::Running).await;
}

/// A candidate launch forks no member of a mob that a shutdown stopped, and
/// says so before the fork's durable child session exists: a stopped mob
/// seats no child, and the session a fork commits first would stay.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_refuses_a_member_fork_in_a_mob_left_stopped() {
    a_candidate_refuses_a_member_fork(Left::Stopped).await;
}

/// The control of the fork rows: over a directory left by a shutdown, a
/// launch that speaks for the composition forks the stored member, the
/// child takes a turn, and the directory comparison sees it.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_forks_the_member() {
    let directory = Directory::left_with_a_member(Left::Stopped).await;

    let authoritative = directory
        .launch(CompositionAuthority::Authoritative, Discovers::Nothing)
        .await
        .unwrap();
    let forked = authoritative
        .fork_member(STORED, worker("candidate-forked"), None)
        .await
        .map(|outcome| outcome.member_alias);
    let with_the_child = roster(&authoritative).await;
    let then = match &forked {
        Ok(_) => first_turn_runs(&authoritative, "candidate-forked").await,
        Err(_) => String::new(),
    };
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    let changes = directory.changes();

    if let Err(refused) = forked {
        panic!("an authoritative launch refused the fork: {refused}");
    }
    assert_eq!(with_the_child, ["candidate-forked", STORED]);
    assert_eq!(then, "its first turn ran to its end");
    assert!(
        !changes.is_empty(),
        "the comparison sees what the fork and the turn wrote"
    );
}

/// A candidate launch with a discovery over a directory left as `left`
/// starts, does not ask the discovery at its start and spawns no member it
/// names; and a rediscover, which resets the mob before it asks the
/// discovery, is refused in the candidate launch's words before the reset
/// and before the discovery is asked. The directory holds what it held.
async fn a_candidate_neither_discovers_nor_rediscovers(left: Left) {
    let directory = Directory::left(left).await;
    let asked = Arc::new(AtomicUsize::new(0));

    let candidate = match directory
        .launch(
            CompositionAuthority::NonAuthoritative,
            Discovers::OneMember(&asked),
        )
        .await
    {
        Ok(candidate) => candidate,
        Err(refused) => panic!(
            "{left:?}: a candidate launch with a discovery did not start: {refused}; {} entries \
             of the state directory differ",
            directory.changes().len()
        ),
    };
    assert!(!candidate.speaks_for_composition());
    let asked_at_the_start = asked.load(Ordering::SeqCst);
    let rediscovered = candidate
        .rediscover()
        .await
        .map(|report| report.map(|report| report.spawned));
    shut_down_for_reopen(&candidate).await;
    drop(candidate);
    let changes = directory.changes();

    let refused = match rediscovered {
        Ok(spawned) => panic!(
            "{left:?}: a candidate launch rediscovered its mob and spawned {spawned:?}; {} \
             entries of the state directory differ, the first: {:#?}",
            changes.len(),
            changes.iter().take(8).collect::<Vec<_>>()
        ),
        Err(refused) => refused,
    };
    assert!(refused.is_candidate_launch_refusal(), "{left:?}: {refused}");
    assert!(
        refused
            .to_string()
            .contains("a candidate launch resets and rediscovers no mob"),
        "{left:?}: {refused}"
    );
    assert_eq!(
        asked_at_the_start, 0,
        "{left:?}: a candidate launch asked its discovery at its start"
    );
    assert_eq!(
        asked.load(Ordering::SeqCst),
        0,
        "{left:?}: a refused rediscover asked the discovery"
    );
    assert!(
        changes.is_empty(),
        "{left:?}: a candidate launch changed the state directory: {changes:#?}"
    );
}

/// A candidate launch with a discovery over a mob that was left running
/// spawns nothing at its start and rediscovers nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_neither_discovers_nor_rediscovers_in_a_mob_left_running() {
    a_candidate_neither_discovers_nor_rediscovers(Left::Running).await;
}

/// A candidate launch with a discovery over a mob that a shutdown stopped
/// starts: it asks no discovery, so no spawn meets the stopped mob.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_neither_discovers_nor_rediscovers_in_a_mob_left_stopped() {
    a_candidate_neither_discovers_nor_rediscovers(Left::Stopped).await;
}

/// The control of the discovery rows: over a directory left by a shutdown,
/// a launch that speaks for the composition asks its discovery at its start
/// and spawns the member it names, asks it again and rediscovers on request,
/// and the directory comparison sees it.
#[tokio::test(flavor = "multi_thread")]
async fn an_authoritative_launch_discovers_and_rediscovers() {
    let directory = Directory::left(Left::Stopped).await;
    let asked = Arc::new(AtomicUsize::new(0));

    let authoritative = directory
        .launch(
            CompositionAuthority::Authoritative,
            Discovers::OneMember(&asked),
        )
        .await
        .unwrap();
    let asked_at_the_start = asked.load(Ordering::SeqCst);
    let rediscovered = authoritative
        .rediscover()
        .await
        .map(|report| report.map(|report| report.spawned));
    shut_down_for_reopen(&authoritative).await;
    drop(authoritative);
    let changes = directory.changes();

    assert_eq!(
        asked_at_the_start, 1,
        "a launch that speaks for the composition asks its discovery once at its start"
    );
    match rediscovered {
        Ok(spawned) => assert_eq!(
            spawned,
            Some(vec!["candidate-discovered".to_string()]),
            "a launch with a discovery spawns what it names again"
        ),
        Err(refused) => panic!("an authoritative launch refused the rediscover: {refused}"),
    }
    assert_eq!(
        asked.load(Ordering::SeqCst),
        2,
        "a rediscover asks the discovery once more"
    );
    assert!(
        !changes.is_empty(),
        "the comparison sees what the discovery's member wrote"
    );
}
