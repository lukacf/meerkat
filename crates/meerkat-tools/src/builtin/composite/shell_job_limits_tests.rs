//! The shell's limits on running processes, through the dispatcher an agent
//! calls.
//!
//! A background call over a limit is admitted and waits for a slot. It is
//! not refused, and it does not leave a failed job behind. The limits are
//! the session's own, the realm's, and the mob's of the member the host
//! recorded on the job.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::shell_beside_file_tools_tests::{
    NoProjection, call, call_as, enabling, ended, job_of, printed, project_with_background_jobs,
    sh_config, try_call_as,
};
use super::*;
use crate::builtin::MemoryTaskStore;
use crate::builtin::shell::{
    JobQueueScope, ShellCapacityRefusal, ShellCapacityRefusalCause, ShellJobLimits,
};
use meerkat_core::ops_lifecycle::{
    OperationId, OperationKind, OperationResult, OperationSpec, OperationStarterJob,
    OpsLifecycleRegistry,
};
use meerkat_jobs::{
    CapacityClaimOutcome, DetachedJobError, DetachedJobStore, InsertJobOutcome, JobCapacityRequest,
    JobOutboxCommitSignal, JobOutboxEntry, JobSubmissionKey, OriginMemberId,
    PredicateDeliveryCommit, PredicateDeliveryCommitOutcome, PredicateDeliveryIdentity,
    PredicateDeliveryReceipt, StoredJob,
};
use meerkat_runtime::RuntimeOpsLifecycleRegistry;
use serde_json::json;
use std::time::Duration;

/// A job that runs until the file `release` exists in the project root, so a
/// row decides when the slot it holds becomes free.
const HOLDS_A_SLOT: &str = "while [ ! -e release ]; do sleep 0.05; done; echo first done";

/// A job that runs until the file `name` exists in the project root.
fn holds_until(name: &str) -> String {
    format!("while [ ! -e {name} ]; do sleep 0.05; done; echo {name} seen")
}

/// The limits a row sets for one session's tools: the session's own, which
/// the shell's config holds, and the ones its durable job runtime holds (the
/// queue's bound, the mob's limit, the realm's limit).
struct Limits {
    max_concurrent_processes: usize,
    jobs: ShellJobLimits,
}

/// One host: a job store and a project root that its sessions share.
struct Host {
    _temp: tempfile::TempDir,
    root: PathBuf,
    jobs: Arc<dyn DetachedJobStore>,
    blobs: Arc<dyn BlobStore>,
}

impl Host {
    fn new() -> Self {
        Self::over(|store| store)
    }

    /// A host whose job store is `wrap` of the SQLite store.
    fn over(wrap: impl FnOnce(Arc<dyn DetachedJobStore>) -> Arc<dyn DetachedJobStore>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("work");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let jobs = wrap(Arc::new(
            meerkat_jobs::SqliteDetachedJobStore::open(temp.path().join("jobs.db")).unwrap(),
        ));
        let blobs: Arc<dyn BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(temp.path().join("blobs")));
        Self {
            _temp: temp,
            root,
            jobs,
            blobs,
        }
    }

    /// The tools of `session` over this host's store, with the session's
    /// operations counted in `registry`.
    fn session(
        &self,
        session: &SessionId,
        registry: Arc<RuntimeOpsLifecycleRegistry>,
        configure: impl FnOnce(&mut Limits),
    ) -> CompositeDispatcher {
        self.session_under("plain-realm", session, registry, configure)
    }

    /// The same for a session that builds under the realm id `realm`, as a
    /// mob's member builds under its mob's.
    fn session_under(
        &self,
        realm: &str,
        session: &SessionId,
        registry: Arc<RuntimeOpsLifecycleRegistry>,
        configure: impl FnOnce(&mut Limits),
    ) -> CompositeDispatcher {
        self.session_in(false, realm, session, registry, configure)
    }

    /// The tools of `session` as a host process started after this one
    /// builds them: over the same store, holding none of the jobs this
    /// process left waiting.
    fn session_after_a_restart(
        &self,
        session: &SessionId,
        configure: impl FnOnce(&mut Limits),
    ) -> CompositeDispatcher {
        self.session_in(
            true,
            "plain-realm",
            session,
            Arc::new(RuntimeOpsLifecycleRegistry::new()),
            configure,
        )
    }

    fn session_in(
        &self,
        another_process: bool,
        realm: &str,
        session: &SessionId,
        registry: Arc<RuntimeOpsLifecycleRegistry>,
        configure: impl FnOnce(&mut Limits),
    ) -> CompositeDispatcher {
        let mut config = sh_config(&self.root);
        let mut limits = Limits {
            max_concurrent_processes: config.max_concurrent_processes,
            jobs: ShellJobLimits::default(),
        };
        configure(&mut limits);
        config.max_concurrent_processes = limits.max_concurrent_processes;
        let runtime = DurableShellJobRuntime::new(
            realm,
            session.clone(),
            self.jobs.clone(),
            self.blobs.clone(),
            Arc::new(NoProjection),
        )
        .unwrap()
        .with_job_limits(limits.jobs);
        let runtime = if another_process {
            runtime.in_a_process_of_its_own()
        } else {
            runtime
        };
        CompositeDispatcher::new_with_ops_lifecycle_and_durable_shell(
            Arc::new(MemoryTaskStore::new()),
            &enabling(&[
                "shell",
                "shell_job_status",
                "shell_jobs",
                "shell_job_cancel",
                "monitor_start",
            ]),
            None,
            Some(config),
            None,
            Some(session.to_string()),
            Some(registry),
            Some(runtime),
        )
        .expect("composite dispatcher")
    }

    /// The tools of a new session with a registry of its own.
    fn new_session(&self, configure: impl FnOnce(&mut Limits)) -> CompositeDispatcher {
        self.session(
            &SessionId::new(),
            Arc::new(RuntimeOpsLifecycleRegistry::new()),
            configure,
        )
    }

    fn release(&self, name: &str) {
        std::fs::write(self.root.join(name), "").unwrap();
    }

    fn has(&self, name: &str) -> bool {
        self.root.join(name).exists()
    }
}

/// A job store as a host places one in front of the SQLite store. It records
/// the member address of the submitting session on a new job, as the facade's
/// store does, and it can stand for a store that judges no capacity.
struct HostStore {
    inner: Arc<dyn DetachedJobStore>,
    members: Vec<(SessionId, String)>,
    judges_capacity: bool,
    /// While set, a replacement that ends a job fails: the store cannot
    /// record an end. A running job's lease renewals still land, and a
    /// capacity-judged claim still answers.
    refuses_ends: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl DetachedJobStore for HostStore {
    async fn insert_deduplicated(
        &self,
        mut job: StoredJob,
    ) -> Result<InsertJobOutcome, DetachedJobError> {
        if job.spec.origin_member_id.is_none()
            && let Some((_, address)) = self
                .members
                .iter()
                .find(|(session, _)| *session == job.spec.origin_session_id)
        {
            job.spec.origin_member_id = Some(OriginMemberId::new(address.clone())?);
        }
        self.inner.insert_deduplicated(job).await
    }

    async fn get(
        &self,
        job_id: &meerkat_jobs::JobId,
    ) -> Result<Option<StoredJob>, DetachedJobError> {
        self.inner.get(job_id).await
    }

    async fn get_by_submission_key(
        &self,
        realm_id: &str,
        submission_key: &JobSubmissionKey,
    ) -> Result<Option<StoredJob>, DetachedJobError> {
        self.inner
            .get_by_submission_key(realm_id, submission_key)
            .await
    }

    async fn compare_and_swap(
        &self,
        expected_revision: u64,
        replacement: StoredJob,
    ) -> Result<StoredJob, DetachedJobError> {
        if replacement.terminal_result.is_some()
            && self.refuses_ends.load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(DetachedJobError::Store(
                "this store cannot end a job now".into(),
            ));
        }
        self.inner
            .compare_and_swap(expected_revision, replacement)
            .await
    }

    fn judges_capacity(&self) -> bool {
        self.judges_capacity && self.inner.judges_capacity()
    }

    async fn compare_and_swap_within_capacity(
        &self,
        expected_revision: u64,
        replacement: StoredJob,
        capacity: &JobCapacityRequest,
    ) -> Result<CapacityClaimOutcome, DetachedJobError> {
        if !self.judges_capacity {
            return Err(DetachedJobError::Store(
                "this store judges no capacity".into(),
            ));
        }
        self.inner
            .compare_and_swap_within_capacity(expected_revision, replacement, capacity)
            .await
    }

    async fn predicate_delivery_receipt(
        &self,
        job_id: &meerkat_jobs::JobId,
        identity: &PredicateDeliveryIdentity,
    ) -> Result<Option<PredicateDeliveryReceipt>, DetachedJobError> {
        self.inner
            .predicate_delivery_receipt(job_id, identity)
            .await
    }

    async fn commit_predicate_delivery(
        &self,
        expected_revision: u64,
        replacement: StoredJob,
        commit: PredicateDeliveryCommit,
    ) -> Result<PredicateDeliveryCommitOutcome, DetachedJobError> {
        self.inner
            .commit_predicate_delivery(expected_revision, replacement, commit)
            .await
    }

    async fn list_pending_outbox(
        &self,
        limit: usize,
    ) -> Result<Vec<JobOutboxEntry>, DetachedJobError> {
        self.inner.list_pending_outbox(limit).await
    }

    async fn list_for_origin(
        &self,
        realm_id: &str,
        origin_session_id: &SessionId,
        limit: usize,
    ) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner
            .list_for_origin(realm_id, origin_session_id, limit)
            .await
    }

    async fn list_all(&self, limit: usize) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner.list_all(limit).await
    }

    async fn count_pending_outbox_jobs(
        &self,
        realm_id: Option<&str>,
    ) -> Result<u64, DetachedJobError> {
        self.inner.count_pending_outbox_jobs(realm_id).await
    }

    async fn list_census_candidates(
        &self,
        realm_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<StoredJob>, DetachedJobError> {
        self.inner.list_census_candidates(realm_id, limit).await
    }

    fn is_persistent(&self) -> bool {
        self.inner.is_persistent()
    }

    fn outbox_commit_signal(&self) -> JobOutboxCommitSignal {
        self.inner.outbox_commit_signal()
    }
}

/// A background call's receipt, or the refusal.
async fn background(
    dispatcher: &dyn AgentToolDispatcher,
    call_id: &str,
    command: &str,
) -> Result<String, ToolError> {
    try_call_as(
        dispatcher,
        call_id,
        "shell",
        json!({ "command": command, "background": true }),
    )
    .await
}

/// The job of an admitted background call.
async fn background_job(
    dispatcher: &dyn AgentToolDispatcher,
    call_id: &str,
    command: &str,
) -> String {
    job_of(
        &background(dispatcher, call_id, command)
            .await
            .unwrap_or_else(|error| panic!("background call {call_id} was refused: {error}")),
    )
}

async fn status(dispatcher: &dyn AgentToolDispatcher, job_id: &str) -> String {
    call(dispatcher, "shell_job_status", json!({ "job_id": job_id })).await
}

/// The job's status once its first line holds `needle`.
async fn status_once(dispatcher: &dyn AgentToolDispatcher, job_id: &str, needle: &str) -> String {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let text = status(dispatcher, job_id).await;
            if text.lines().next().unwrap_or_default().contains(needle) {
                break text;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the status of {job_id} never read {needle:?}"))
}

/// The session's jobs as `shell_jobs` lists them.
async fn listed(dispatcher: &dyn AgentToolDispatcher) -> Vec<Value> {
    let text = call(dispatcher, "shell_jobs", json!({})).await;
    serde_json::from_str::<Vec<Value>>(&text).expect("shell_jobs answers a JSON list")
}

fn listed_job<'a>(jobs: &'a [Value], job_id: &str) -> &'a Value {
    jobs.iter()
        .find(|job| job["id"].as_str() == Some(job_id))
        .unwrap_or_else(|| panic!("{job_id} is not listed: {jobs:?}"))
}

/// With room for one process, a second background call waits for the first.
/// It answers its job like any background call; while the first runs, that
/// job reads queued and has not started; once the first has ended it runs
/// and ends with its own output.
#[tokio::test]
async fn a_background_call_over_the_limit_waits_and_runs_when_a_slot_is_free() {
    let project = project_with_background_jobs(|config| config.max_concurrent_processes = 1);
    let dispatcher = &project.dispatcher;

    let first = job_of(
        &try_call_as(
            dispatcher,
            "first-call",
            "shell",
            json!({ "command": HOLDS_A_SLOT, "background": true }),
        )
        .await
        .expect("the first background call takes the only slot"),
    );

    let second = try_call_as(
        dispatcher,
        "second-call",
        "shell",
        json!({ "command": "touch second-started; echo second done", "background": true }),
    )
    .await;
    let second =
        job_of(&second.expect("a background call over the limit is admitted, not refused"));
    assert_ne!(second, first, "the waiting call has a job of its own");

    let waiting = call(dispatcher, "shell_job_status", json!({ "job_id": second })).await;
    assert!(
        waiting.contains(" queued"),
        "the waiting job reads queued: {waiting}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !project.root.join("second-started").exists(),
        "the waiting job has not started while the first holds the only slot"
    );

    std::fs::write(project.root.join("release"), "").unwrap();
    let first_status = ended(dispatcher, &first).await;
    assert_eq!(printed(&first_status), "first done", "{first_status}");

    let second_status = ended(dispatcher, &second).await;
    assert_eq!(
        printed(&second_status),
        "second done",
        "the waiting job ran once the slot was free: {second_status}"
    );
    assert!(
        project.root.join("second-started").exists(),
        "the waiting job's command ran"
    );
}

/// A waiting job says why it waits and where it stands, in its receipt, in
/// its status and in the list; the place moves up as the jobs ahead start,
/// and a job that runs says nothing of a queue.
#[tokio::test]
async fn a_waiting_job_says_why_it_waits_and_where_it_stands() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);

    let first = background_job(&dispatcher, "call-1", &holds_until("release-1")).await;
    let second_receipt = background(&dispatcher, "call-2", &holds_until("release-2"))
        .await
        .expect("the second call waits");
    let second = job_of(&second_receipt);
    let third = background_job(&dispatcher, "call-3", "echo third done").await;

    let receipt: Value = serde_json::from_str(&second_receipt).unwrap();
    assert_eq!(
        receipt["queue"],
        json!({ "scope": "session", "limit": 1, "position": 1 }),
        "the receipt says the job has not started and why: {second_receipt}"
    );
    assert!(
        receipt["message"]
            .as_str()
            .is_some_and(|message| message.contains("It has not started")),
        "{second_receipt}"
    );

    assert_eq!(
        status(&dispatcher, &second).await,
        format!(
            "job {second} queued: position 1 in this session's queue, waiting for a slot \
             (limit 1 per session)"
        )
    );
    assert_eq!(
        status(&dispatcher, &third).await,
        format!(
            "job {third} queued: position 2 in this session's queue, waiting for a slot \
             (limit 1 per session)"
        )
    );

    let jobs = listed(&dispatcher).await;
    assert_eq!(jobs.len(), 3, "{jobs:?}");
    assert_eq!(listed_job(&jobs, &first)["status"], "running");
    assert!(
        listed_job(&jobs, &first).get("queue").is_none(),
        "a running job names no queue: {jobs:?}"
    );
    assert_eq!(listed_job(&jobs, &second)["status"], "queued");
    assert_eq!(
        listed_job(&jobs, &second)["queue"],
        json!({ "scope": "session", "limit": 1, "position": 1 })
    );
    assert_eq!(
        listed_job(&jobs, &third)["queue"],
        json!({ "scope": "session", "limit": 1, "position": 2 })
    );

    // The first ends: the second starts, and the third moves up.
    host.release("release-1");
    ended(&dispatcher, &first).await;
    let running = status_once(&dispatcher, &second, " running (").await;
    assert!(!running.contains("queue"), "{running}");
    assert_eq!(
        status(&dispatcher, &third).await,
        format!(
            "job {third} queued: position 1 in this session's queue, waiting for a slot \
             (limit 1 per session)"
        )
    );

    host.release("release-2");
    ended(&dispatcher, &second).await;
    let third_status = ended(&dispatcher, &third).await;
    assert_eq!(printed(&third_status), "third done", "{third_status}");
}

/// The queue of one session has a bound. A call that would wait beyond it is
/// refused with the reason, and nothing of it is stored. With a bound of 0
/// nothing waits: a call over the limit is refused as before this release,
/// and nothing of it is stored either.
#[tokio::test]
async fn a_full_queue_refuses_the_call_and_stores_nothing() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| {
        config.max_concurrent_processes = 1;
        config.jobs.max_queued_jobs = 1;
    });
    let _first = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let _second = background_job(&dispatcher, "call-2", "echo second done").await;

    let refused = background(&dispatcher, "call-3", "touch third-started")
        .await
        .expect_err("the queue holds one job; a second waiting call is refused");
    let refused = refused.to_string();
    assert!(
        refused.contains("the session's queue of waiting shell jobs is full (1 of 1)")
            && refused.contains("1 of 1 shell processes are running in this session"),
        "{refused}"
    );
    assert_eq!(
        listed(&dispatcher).await.len(),
        2,
        "nothing of the refused call is stored"
    );
    host.release("release");

    let no_queue = Host::new();
    let dispatcher = no_queue.new_session(|config| {
        config.max_concurrent_processes = 1;
        config.jobs.max_queued_jobs = 0;
    });
    let first = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let refused = background(&dispatcher, "call-2", "touch second-started")
        .await
        .expect_err("with a bound of 0 nothing waits");
    let refused = refused.to_string();
    assert!(
        refused.contains("shell process limit reached: 1 of 1 running in this session")
            && refused.contains("does not wait for a slot"),
        "{refused}"
    );
    let jobs = listed(&dispatcher).await;
    assert_eq!(jobs.len(), 1, "nothing of the refused call is stored");
    assert_eq!(listed_job(&jobs, &first)["status"], "running");
    no_queue.release("release");
    ended(&dispatcher, &first).await;
    assert!(!no_queue.has("second-started"));
}

/// The realm's limit is shared by the sessions of one store: a job of one
/// session waits while a job of another holds the realm's only slot, says so,
/// and runs when that job ends. The other session's job is not in its list.
#[tokio::test]
async fn a_realm_limit_is_shared_by_the_sessions_of_one_store() {
    let host = Host::new();
    let one = host.new_session(|config| config.jobs.max_concurrent_processes_per_realm = 1);
    let other = host.new_session(|config| config.jobs.max_concurrent_processes_per_realm = 1);

    let holder = background_job(&one, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&other, "call-1", "touch other-started; echo other done").await;

    assert_eq!(
        status(&other, &waiting).await,
        format!(
            "job {waiting} queued: position 1 in this session's queue, waiting for a slot \
             (limit 1 per realm)"
        )
    );
    let jobs = listed(&other).await;
    assert_eq!(jobs.len(), 1, "a session lists its own jobs only: {jobs:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!host.has("other-started"));

    host.release("release");
    ended(&one, &holder).await;
    let other_status = ended(&other, &waiting).await;
    assert_eq!(printed(&other_status), "other done", "{other_status}");
}

/// The mob's limit counts the jobs of one mob's members, by the member
/// address the host recorded on each job: a second member of the same mob
/// waits, a member of another mob does not.
#[tokio::test]
async fn a_mob_limit_counts_the_members_of_one_mob_only() {
    let (anna, ben, cara) = (SessionId::new(), SessionId::new(), SessionId::new());
    let members = vec![
        (
            anna.clone(),
            "rt:mob-member:ops:018f6a3e-0000-7000-8000-000000000001:anna:1".to_string(),
        ),
        (
            ben.clone(),
            "rt:mob-member:ops:018f6a3e-0000-7000-8000-000000000001:ben:3".to_string(),
        ),
        // Another mob, whose id begins with the first one's.
        (
            cara.clone(),
            "rt:mob-member:ops-two:018f6a3e-0000-7000-8000-000000000001:cara:1".to_string(),
        ),
    ];
    let host = Host::over(|inner| {
        Arc::new(HostStore {
            inner,
            members,
            judges_capacity: true,
            refuses_ends: Arc::default(),
        })
    });
    let tools = |session: &SessionId| {
        host.session(
            session,
            Arc::new(RuntimeOpsLifecycleRegistry::new()),
            |config| config.jobs.max_concurrent_processes_per_mob = 1,
        )
    };
    let (anna, ben, cara) = (tools(&anna), tools(&ben), tools(&cara));

    let holder = background_job(&anna, "call-1", HOLDS_A_SLOT).await;
    let same_mob = background_job(&ben, "call-1", "touch ben-started; echo ben done").await;
    let other_mob = background_job(&cara, "call-1", "echo cara done").await;

    assert_eq!(
        status(&ben, &same_mob).await,
        format!(
            "job {same_mob} queued: position 1 in this session's queue, waiting for a slot \
             (limit 1 per mob)"
        )
    );
    let cara_status = ended(&cara, &other_mob).await;
    assert_eq!(
        printed(&cara_status),
        "cara done",
        "a member of another mob is not held: {cara_status}"
    );
    assert!(!host.has("ben-started"));

    host.release("release");
    ended(&anna, &holder).await;
    let ben_status = ended(&ben, &same_mob).await;
    assert_eq!(printed(&ben_status), "ben done", "{ben_status}");
}

/// A job left waiting by a session's tools that the same host process then
/// built again (the tools gone, new ones over the same store) is still this
/// process's: the session's first shell job call starts it.
#[tokio::test]
async fn a_job_left_waiting_by_tools_this_process_built_again_starts_at_the_first_job_call() {
    let host = Host::new();
    let session = SessionId::new();
    let before = host.session(
        &session,
        Arc::new(RuntimeOpsLifecycleRegistry::new()),
        |config| config.max_concurrent_processes = 1,
    );
    let _holder = background_job(&before, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&before, "call-2", "touch second-started; echo second done").await;
    assert!(status(&before, &waiting).await.contains(" queued: "));
    // The tools are gone: their count of the session's operations and the
    // waiter of their queue with them.
    drop(before);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!host.has("second-started"));

    let after = host.session(
        &session,
        Arc::new(RuntimeOpsLifecycleRegistry::new()),
        |config| config.max_concurrent_processes = 1,
    );
    let after_status = ended(&after, &waiting).await;
    assert_eq!(
        printed(&after_status),
        "second done",
        "the job left waiting ran once the tools were built again: {after_status}"
    );
    host.release("release");
}

/// The stored job, as the job store holds it.
async fn stored_job(host: &Host, job_id: &str) -> StoredJob {
    host.jobs
        .get(&meerkat_jobs::JobId::new(job_id.to_owned()).unwrap())
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("{job_id} is not stored"))
}

/// How a job that an earlier host process left waiting ends.
fn left_waiting_at_a_restart() -> Option<meerkat_jobs::JobTerminalResult> {
    Some(meerkat_jobs::JobTerminalResult::NeedsAttention {
        reason: meerkat_jobs::JobFailureCode::new("shell_job_left_waiting_at_host_restart")
            .unwrap(),
    })
}

/// A waiting job does not outlive the host process that held it. The
/// session's first shell job call in a later process ends it, told: it reads
/// as needing attention with a code that says why, its operation is over,
/// and it is never started, also not when the slot it waited for is free.
#[tokio::test]
async fn a_job_an_earlier_process_left_waiting_ends_told_at_the_first_job_call() {
    let host = Host::new();
    let session = SessionId::new();
    let before = host.session(
        &session,
        Arc::new(RuntimeOpsLifecycleRegistry::new()),
        |config| config.max_concurrent_processes = 1,
    );
    let _holder = background_job(&before, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&before, "call-2", "touch second-started; echo second done").await;
    assert!(status(&before, &waiting).await.contains(" queued: "));
    drop(before);

    // A later host process: it holds none of the jobs the first left
    // waiting, and its session has room (nothing of it runs here).
    let after = host.session_after_a_restart(&session, |config| {
        config.max_concurrent_processes = 1;
    });
    let manager = after.shell_job_manager().expect("the shell's manager");
    let told = status(&after, &waiting).await;
    assert!(
        told.contains("shell_job_left_waiting_at_host_restart"),
        "the session's first shell job call reads why the job ended: {told}"
    );
    assert_eq!(
        stored_job(&host, &waiting).await.terminal_result,
        left_waiting_at_a_restart(),
        "the job ended, typed"
    );
    let operation = manager
        .ops_lifecycle_snapshot(&crate::builtin::shell::JobId::from_string(&waiting))
        .await
        .expect("the job has an operation")
        .expect("the operation is registered");
    assert!(
        operation.terminal,
        "the ended job's operation is over with it: {operation:?}"
    );
    // An ended job is never started: the slot it waited for is free in this
    // process, and a second call starts nothing either.
    let again = status(&after, &waiting).await;
    assert!(
        again.contains("shell_job_left_waiting_at_host_restart"),
        "{again}"
    );
    assert!(!host.has("second-started"), "the job was started");
    host.release("release");
}

/// A model-call boundary starts no waiting job. With tools the same host
/// process built again, the session's first boundary reads its jobs, as it
/// does to find one the host lost, and runs the recovery pass for the job
/// that has not ended; that pass leaves the job waiting, and the session's
/// first shell job call starts it.
#[tokio::test]
async fn a_model_call_boundary_starts_no_waiting_job() {
    let host = Host::new();
    let session = SessionId::new();
    let before = host.session(
        &session,
        Arc::new(RuntimeOpsLifecycleRegistry::new()),
        |config| config.max_concurrent_processes = 1,
    );
    let _holder = background_job(&before, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&before, "call-2", "touch second-started; echo second done").await;
    assert!(status(&before, &waiting).await.contains(" queued: "));
    drop(before);

    let after = host.session(
        &session,
        Arc::new(RuntimeOpsLifecycleRegistry::new()),
        |config| config.max_concurrent_processes = 1,
    );
    // An agent's build hands the session's tools out as its completion
    // enrichment; from then on a boundary's poll recovers.
    assert!(after.completion_enrichment().is_some());
    let manager = after.shell_job_manager().expect("the shell's manager");
    assert!(
        manager.boundary_read_owed(),
        "a new manager owes its first boundary the read"
    );
    after.poll_external_updates().await;
    assert!(
        !manager.boundary_read_owed(),
        "the boundary read the session's jobs"
    );
    // The pass that would have started it claims its attempt in the store
    // before it returns: the job still waits, unclaimed.
    let stored = stored_job(&host, &waiting).await;
    assert_eq!(
        (
            stored.machine_state.lifecycle_phase,
            stored.machine_state.capacity_wait
        ),
        (
            meerkat_jobs::JobPhase::Queued,
            meerkat_jobs::JobCapacityWait::Session
        ),
        "a model-call boundary started the waiting job"
    );
    assert!(!host.has("second-started"));

    let after_status = ended(&after, &waiting).await;
    assert_eq!(
        printed(&after_status),
        "second done",
        "the session's first shell job call started it: {after_status}"
    );
    host.release("release");
}

/// In a later host process the session's first model-call boundary ends the
/// job an earlier process left waiting, told, as a shell job call does, and
/// starts nothing: the boundary's read finds a job that has not ended, its
/// recovery pass ends it, and its operation is over, which is what puts the
/// end before the model at that call.
#[tokio::test]
async fn a_model_call_boundary_ends_a_job_an_earlier_process_left_waiting() {
    let host = Host::new();
    let session = SessionId::new();
    let before = host.session(
        &session,
        Arc::new(RuntimeOpsLifecycleRegistry::new()),
        |config| config.max_concurrent_processes = 1,
    );
    let _holder = background_job(&before, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&before, "call-2", "touch second-started; echo second done").await;
    assert!(status(&before, &waiting).await.contains(" queued: "));
    drop(before);

    let after = host.session_after_a_restart(&session, |config| {
        config.max_concurrent_processes = 1;
    });
    assert!(after.completion_enrichment().is_some());
    let manager = after.shell_job_manager().expect("the shell's manager");
    after.poll_external_updates().await;

    assert_eq!(
        stored_job(&host, &waiting).await.terminal_result,
        left_waiting_at_a_restart(),
        "the boundary ended the job, typed"
    );
    let operation = manager
        .ops_lifecycle_snapshot(&crate::builtin::shell::JobId::from_string(&waiting))
        .await
        .expect("the job has an operation")
        .expect("the operation is registered");
    assert!(
        operation.terminal,
        "the ended job's operation is over with it: {operation:?}"
    );
    assert!(!host.has("second-started"), "the job was started");
    host.release("release");
}

/// A waiting job that the queue starts owes the session's next model-call
/// boundary its read, as a job a call starts does. While the job waits
/// behind another session's job and none of its own session runs, a boundary
/// reads once and then no boundary reads again; once the queue has started
/// the job, the next boundary reads the session's jobs again, so a job its
/// host then loses is found.
#[tokio::test]
async fn a_job_the_queue_starts_owes_the_next_model_call_boundary_its_read() {
    let host = Host::new();
    let one = host.new_session(|config| config.jobs.max_concurrent_processes_per_realm = 1);
    let other = host.new_session(|config| config.jobs.max_concurrent_processes_per_realm = 1);
    assert!(other.completion_enrichment().is_some());
    let manager = other.shell_job_manager().expect("the shell's manager");

    let holder = background_job(&one, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&other, "call-1", &holds_until("second")).await;
    assert_eq!(
        stored_job(&host, &waiting)
            .await
            .machine_state
            .capacity_wait,
        meerkat_jobs::JobCapacityWait::Realm
    );

    other.poll_external_updates().await;
    assert!(
        !manager.boundary_read_owed(),
        "the boundary read; no job of the session runs, so no boundary reads again"
    );
    assert_eq!(
        stored_job(&host, &waiting)
            .await
            .machine_state
            .capacity_wait,
        meerkat_jobs::JobCapacityWait::Realm,
        "the boundary left the job waiting"
    );

    host.release("release");
    ended(&one, &holder).await;
    status_once(&other, &waiting, " running (").await;
    assert!(
        manager.boundary_read_owed(),
        "the job the queue started owes the next boundary its read"
    );
    other.poll_external_updates().await;
    assert!(
        !manager.boundary_read_owed(),
        "the boundary read the session's jobs again"
    );

    host.release("second");
    ended(&other, &waiting).await;
}

/// A waiting job can be cancelled. It never runs, and the job behind it takes
/// its place.
#[tokio::test]
async fn a_waiting_job_can_be_cancelled_and_never_runs() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let first = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let second = background_job(&dispatcher, "call-2", "touch second-started").await;
    let third = background_job(&dispatcher, "call-3", "echo third done").await;

    let cancelled = call(&dispatcher, "shell_job_cancel", json!({ "job_id": second })).await;
    let cancelled: Value = serde_json::from_str(&cancelled).unwrap();
    assert_eq!(cancelled["status"], "cancelled", "{cancelled}");
    assert!(
        status(&dispatcher, &second).await.contains(" cancelled"),
        "the cancelled job reads cancelled"
    );
    assert_eq!(
        status(&dispatcher, &third).await,
        format!(
            "job {third} queued: position 1 in this session's queue, waiting for a slot \
             (limit 1 per session)"
        ),
        "the job behind the cancelled one moved up"
    );

    host.release("release");
    ended(&dispatcher, &first).await;
    let third_status = ended(&dispatcher, &third).await;
    assert_eq!(printed(&third_status), "third done", "{third_status}");
    assert!(!host.has("second-started"), "the cancelled job never ran");
}

/// A cancel gives up this process's hold on a waiting job only under the
/// admission lock. A pass of the session's queue lists the waiting jobs
/// under that lock; if the cancel gave the hold up beside it, a pass that had
/// listed the job before its cancel was written would find it not held and
/// end it as one an earlier host process left waiting. So while a pass
/// stands in the lock, a cancel that is already written to the store still
/// leaves the job held, and gives the hold up once the pass is through.
#[tokio::test]
async fn a_cancel_gives_up_a_waiting_jobs_hold_only_under_the_admission_lock() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let _first = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let second = background_job(&dispatcher, "call-2", "touch second-started").await;
    let manager = dispatcher.shell_job_manager().expect("the shell's manager");
    let waiting = crate::builtin::shell::JobId::from_string(&second);
    assert!(
        manager.holds_as_waiting(&waiting),
        "this process holds the job it lets wait"
    );

    // Where a pass stands while it works through its list: in the admission
    // lock. This one enters it at the cancel's own entry step, which runs
    // after the cancel's own pass and right before the cancel is written, so
    // it stands there with the job still on its list.
    let pass = std::sync::Mutex::new(None);
    let enter = || -> Result<(), meerkat_core::ToolError> {
        *pass.lock().unwrap() = manager.admission_as_a_pass_holds_it();
        Ok(())
    };
    let cancel = manager.cancel_job_entering(&waiting, Some(&enter));
    tokio::pin!(cancel);
    let written = async {
        while stored_job(&host, &second).await.terminal_result
            != Some(meerkat_jobs::JobTerminalResult::Cancelled)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The cancel goes on as far as it can without the lock.
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    tokio::select! {
        answered = &mut cancel => {
            panic!("the cancel was answered while a pass held the admission lock: {answered:?}")
        }
        reached = tokio::time::timeout(Duration::from_secs(20), written) => {
            reached.expect("the cancel is written to the store");
        }
    }
    assert!(
        pass.lock().unwrap().is_some(),
        "the admission lock was free at the cancel's entry step, and the pass took it"
    );
    assert!(
        manager.holds_as_waiting(&waiting),
        "the cancel is written and a pass still stands in the admission lock: the job must \
         still read as held by this process, or that pass takes it for one an earlier host \
         process left waiting"
    );

    drop(pass.lock().unwrap().take());
    let cancelled = cancel
        .await
        .expect("the cancel ends once the pass is through");
    assert!(
        matches!(
            cancelled,
            crate::builtin::shell::CancelJobDisposition::Cancelled
        ),
        "{cancelled:?}"
    );
    assert!(
        !manager.holds_as_waiting(&waiting),
        "the cancelled job waits no more: its hold is given up"
    );
    assert_eq!(
        stored_job(&host, &second).await.terminal_result,
        Some(meerkat_jobs::JobTerminalResult::Cancelled),
        "the job ended cancelled and nothing rewrote it"
    );
    host.release("release");
    assert!(!host.has("second-started"), "the cancelled job never ran");
}

/// A foreground call holds its turn, so it never waits: over the limit it is
/// refused, and a Rust caller reads the refusal as a typed value.
#[tokio::test]
async fn a_foreground_call_over_the_limit_is_refused_typed() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;

    let refused = try_call_as(
        &dispatcher,
        "call-2",
        "shell",
        json!({ "command": "touch foreground-ran" }),
    )
    .await
    .expect_err("a foreground call over the limit is refused");
    let refused = refused.to_string();
    assert!(
        refused.contains("shell process limit reached: 1 of 1 running in this session")
            && refused.contains("does not wait for a slot"),
        "{refused}"
    );
    assert!(!host.has("foreground-ran"));

    let manager = dispatcher.shell_job_manager().expect("the shell's manager");
    let error = manager
        .acquire_sync_slot()
        .await
        .expect_err("the slot of a foreground call is refused");
    assert_eq!(
        ShellCapacityRefusal::of(&error),
        Some(&ShellCapacityRefusal {
            cause: ShellCapacityRefusalCause::NoRoom,
            scope: JobQueueScope::Session,
            limit: 1,
            running: 1,
            queued: 0,
            queue_bound: 100,
        }),
        "{error}"
    );

    host.release("release");
    ended(&dispatcher, &holder).await;
}

/// A foreground call holds a slot of the session while it runs. A background
/// call made meanwhile waits, and starts when the foreground call ends.
#[tokio::test]
async fn a_waiting_job_starts_when_a_foreground_call_ends() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);

    let foreground = call_as(
        &dispatcher,
        "call-1",
        "shell",
        json!({
            "command": "touch foreground-started; while [ ! -e release ]; do sleep 0.05; done; \
                        echo foreground done"
        }),
    );
    let meanwhile = async {
        tokio::time::timeout(Duration::from_secs(20), async {
            while !host.has("foreground-started") {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the foreground call starts");
        let waiting = background_job(&dispatcher, "call-2", "echo background done").await;
        assert!(
            status(&dispatcher, &waiting).await.contains(" queued: "),
            "the background call waits while the foreground call holds the slot"
        );
        host.release("release");
        ended(&dispatcher, &waiting).await
    };
    let (foreground, background_status) = tokio::join!(foreground, meanwhile);
    assert_eq!(printed(&foreground), "foreground done", "{foreground}");
    assert_eq!(
        printed(&background_status),
        "background done",
        "{background_status}"
    );
}

/// A job store that judges no capacity gives no queue: a background call
/// over the session's limit is refused, as before this release, and nothing
/// of it is stored. A mob's or the realm's limit cannot be held there at
/// all, so a host that configures one gets every background call refused,
/// with the reason, and nothing stored.
#[tokio::test]
async fn a_store_that_judges_no_capacity_refuses_and_stores_nothing() {
    let plain = |inner: Arc<dyn DetachedJobStore>| -> Arc<dyn DetachedJobStore> {
        Arc::new(HostStore {
            inner,
            members: Vec::new(),
            judges_capacity: false,
            refuses_ends: Arc::default(),
        })
    };
    let host = Host::over(plain);
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let first = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let refused = background(&dispatcher, "call-2", "touch second-started")
        .await
        .expect_err("nothing waits in a store that judges no capacity");
    let refused = refused.to_string();
    assert!(
        refused.contains("shell process limit reached: 1 of 1 running in this session"),
        "{refused}"
    );
    assert_eq!(listed(&dispatcher).await.len(), 1);
    // Nothing can wait here, and the typed refusal says so: its queue bound
    // is 0, not the configured bound of a queue that does not exist.
    let manager = dispatcher.shell_job_manager().expect("the shell's manager");
    let error = manager
        .acquire_sync_slot()
        .await
        .expect_err("the first job fills the session's limit");
    let refusal = ShellCapacityRefusal::of(&error).expect("a typed refusal");
    assert_eq!(
        (&refusal.cause, refusal.queue_bound),
        (&ShellCapacityRefusalCause::NoRoom, 0),
        "{error}"
    );
    host.release("release");
    ended(&dispatcher, &first).await;
    assert!(!host.has("second-started"));

    let host = Host::over(plain);
    let dispatcher = host.new_session(|config| config.jobs.max_concurrent_processes_per_realm = 4);
    let refused = background(&dispatcher, "call-1", "touch started")
        .await
        .expect_err("a realm limit this store cannot judge refuses the call");
    assert!(
        refused
            .to_string()
            .contains("a limit of 4 shell processes per realm is configured, but this host's job store cannot judge one"),
        "{refused}"
    );
    // A Rust caller reads the same refusal as a typed value.
    let manager = dispatcher.shell_job_manager().expect("the shell's manager");
    let error = manager
        .spawn_job("touch started", None, 30)
        .await
        .expect_err("refused for a Rust caller too");
    assert_eq!(
        ShellCapacityRefusal::of(&error),
        Some(&ShellCapacityRefusal {
            cause: ShellCapacityRefusalCause::StoreJudgesNoLimit,
            scope: JobQueueScope::Realm,
            limit: 4,
            running: 0,
            queued: 0,
            queue_bound: 0,
        }),
        "{error}"
    );
    assert!(listed(&dispatcher).await.is_empty());
    assert!(!host.has("started"));
}

/// The session's limit counts every operation of the session, not only its
/// shell jobs. A background call waits while another operation holds the
/// last slot, and starts when that operation ends, with no shell call in
/// between.
#[tokio::test]
async fn a_slot_freed_by_another_operation_of_the_session_starts_the_waiting_job() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let dispatcher = host.session(&session, registry.clone(), |config| {
        config.max_concurrent_processes = 1;
    });

    let other = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: other.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: session.clone(),
            display_name: "another operation of the session".to_string(),
            source_label: "test".to_string(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        })
        .unwrap();
    registry.provisioning_succeeded(&other).unwrap();

    let receipt = background(
        &dispatcher,
        "call-1",
        "touch shell-started; echo shell done",
    )
    .await
    .expect("the call waits for the session's slot");
    let waiting = job_of(&receipt);
    let receipt: Value = serde_json::from_str(&receipt).unwrap();
    assert_eq!(
        receipt["queue"],
        json!({ "scope": "session", "limit": 1, "position": 1 })
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!host.has("shell-started"));

    registry
        .complete_operation(
            &other,
            OperationResult {
                id: other.clone(),
                content: String::new(),
                is_error: false,
                duration_ms: 0,
                tokens_used: 0,
            },
        )
        .unwrap();
    // No shell call is made until the job has started.
    tokio::time::timeout(Duration::from_secs(20), async {
        while !host.has("shell-started") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the waiting job starts when the other operation ends");
    let shell_status = ended(&dispatcher, &waiting).await;
    assert_eq!(printed(&shell_status), "shell done", "{shell_status}");
}

/// A worker that died ends nothing: its job stays claimed in the store. It
/// holds its place under the realm's limit only until its attempt lease runs
/// out; the job waiting for that place then starts, with no shell call and no
/// other job ending.
#[tokio::test]
async fn a_dead_workers_place_is_free_once_its_lease_is_over() {
    use meerkat_jobs::{
        AttemptClaim, CanonicalArgumentsHash, DetachedJobService, ExecutionIntentId,
        InteractionLineageId, JobSpec, RestartClass, RunnerHandleRef, RunnerIdentity, ToolIdentity,
        WorkerId,
    };

    let host = Host::new();
    // A shell job of another session, claimed by a worker that is gone. Its
    // lease has four seconds left.
    let service = DetachedJobService::new(host.jobs.clone());
    let lost = service
        .submit(JobSpec::new(
            "plain-realm",
            SessionId::new(),
            ExecutionIntentId::from_string("lost-intent").unwrap(),
            InteractionLineageId::from_string("lost-lineage").unwrap(),
            ToolIdentity::new("shell", "v1").unwrap(),
            RunnerIdentity::new("meerkat.shell", "v1").unwrap(),
            RestartClass::NonResumable,
            CanonicalArgumentsHash::new("sha256:lost").unwrap(),
            JobSubmissionKey::new("lost-submission").unwrap(),
        ))
        .await
        .unwrap();
    let now_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    service
        .claim_attempt(
            &lost.job_id,
            AttemptClaim::new(
                WorkerId::new("a-worker-that-died").unwrap(),
                now_ms,
                now_ms + 4_000,
                RunnerHandleRef::new("gone").unwrap(),
            ),
        )
        .await
        .unwrap();

    let dispatcher = host.new_session(|config| config.jobs.max_concurrent_processes_per_realm = 1);
    let waiting = background_job(&dispatcher, "call-1", "touch started; echo done").await;
    assert_eq!(
        status(&dispatcher, &waiting).await,
        format!(
            "job {waiting} queued: position 1 in this session's queue, waiting for a slot \
             (limit 1 per realm)"
        )
    );

    // No shell call is made until the job has started.
    tokio::time::timeout(Duration::from_secs(20), async {
        while !host.has("started") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the waiting job starts once the dead worker's lease is over");
    let waiting_status = ended(&dispatcher, &waiting).await;
    assert_eq!(printed(&waiting_status), "done", "{waiting_status}");
}

/// The jobs the recovery pass of the 0.9.19 release considers starting,
/// copied from that release's loop over a session's jobs: a queued or
/// retry-scheduled job whose restart class is replayable or
/// checkpoint-resumable. Of those it starts monitors only.
fn released_0_9_19_recovery_considers(job: &StoredJob) -> bool {
    matches!(
        job.machine_state.lifecycle_phase,
        meerkat_jobs::JobPhase::Queued | meerkat_jobs::JobPhase::RetryScheduled
    ) && matches!(
        job.spec.restart_class,
        meerkat_jobs::RestartClass::Replayable | meerkat_jobs::RestartClass::CheckpointResumable
    )
}

/// A job left waiting is a queued shell job. The 0.9.19 release starts no
/// queued shell job, so under it the job stays queued until it is cancelled
/// or the host returns to this release; cancelling it is the same call as
/// for any job.
#[tokio::test]
async fn a_waiting_job_is_left_queued_by_the_recovery_of_the_last_release() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&dispatcher, "call-2", "touch second-started").await;

    let stored = host
        .jobs
        .get(&meerkat_jobs::JobId::new(waiting.clone()).unwrap())
        .await
        .unwrap()
        .expect("the waiting job is stored");
    assert_eq!(
        stored.machine_state.lifecycle_phase,
        meerkat_jobs::JobPhase::Queued
    );
    assert_eq!(
        stored.machine_state.capacity_wait,
        meerkat_jobs::JobCapacityWait::Session
    );
    assert_eq!(
        stored.spec.restart_class,
        meerkat_jobs::RestartClass::NonResumable
    );
    assert!(
        !released_0_9_19_recovery_considers(&stored),
        "the last release's recovery leaves a queued shell job as it is"
    );

    let cancelled = call(
        &dispatcher,
        "shell_job_cancel",
        json!({ "job_id": waiting }),
    )
    .await;
    let cancelled: Value = serde_json::from_str(&cancelled).unwrap();
    assert_eq!(cancelled["status"], "cancelled", "{cancelled}");
    host.release("release");
    ended(&dispatcher, &holder).await;
    assert!(!host.has("second-started"));
}

/// A monitor never waits. Over the session's limit it is refused, and
/// nothing of it is stored: no job, and so no failed job.
#[tokio::test]
async fn a_monitor_over_the_limit_is_refused_and_stores_nothing() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;

    let refused = try_call_as(
        &dispatcher,
        "call-2",
        "monitor_start",
        json!({
            "command": "touch monitor-ran; printf '%s\\n' '{\"type\":\"complete\"}'",
            "protocol": "framed_jsonl",
            "delivery": "record",
            "timeout_secs": 5,
        }),
    )
    .await
    .expect_err("a monitor over the limit is refused");
    let refused = refused.to_string();
    assert!(
        refused.contains("shell process limit reached: 1 of 1 running in this session"),
        "{refused}"
    );
    let jobs = listed(&dispatcher).await;
    assert_eq!(
        jobs.len(),
        1,
        "nothing of the refused monitor is stored: {jobs:?}"
    );
    assert_eq!(listed_job(&jobs, &holder)["status"], "running");

    host.release("release");
    ended(&dispatcher, &holder).await;
    assert!(!host.has("monitor-ran"));
}

/// The realm's limit counts the members of the realm's mobs with the realm's
/// own sessions. A member builds under its mob's realm id and submits its
/// jobs under it, into the same job store: its job waits while a session of
/// the host realm holds the realm's only slot.
#[tokio::test]
async fn the_realm_limit_counts_a_mobs_members_with_the_realms_own_sessions() {
    let host = Host::new();
    let own = host.new_session(|config| config.jobs.max_concurrent_processes_per_realm = 1);
    let member = host.session_under(
        "mob.ops",
        &SessionId::new(),
        Arc::new(RuntimeOpsLifecycleRegistry::new()),
        |config| config.jobs.max_concurrent_processes_per_realm = 1,
    );

    let holder = background_job(&own, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&member, "call-1", "touch member-started; echo member done").await;
    assert_eq!(
        status(&member, &waiting).await,
        format!(
            "job {waiting} queued: position 1 in this session's queue, waiting for a slot \
             (limit 1 per realm)"
        )
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!host.has("member-started"));

    host.release("release");
    ended(&own, &holder).await;
    let member_status = ended(&member, &waiting).await;
    assert_eq!(printed(&member_status), "member done", "{member_status}");
}

/// The queue's waiter exists only while a job of the session waits. A
/// session with no waiting job holds none, so it listens to nothing: not to
/// the job store's signal and not to its own operations' completions.
#[tokio::test]
async fn a_session_holds_a_waiter_only_while_a_job_of_it_waits() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let manager = dispatcher.shell_job_manager().expect("the shell's manager");
    assert!(
        !manager.queue_waiter_armed(),
        "a session that has run nothing holds no waiter"
    );

    let first = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    assert!(
        !manager.queue_waiter_armed(),
        "a job that runs arms no waiter"
    );

    let second = background_job(&dispatcher, "call-2", "echo second done").await;
    assert!(
        manager.queue_waiter_armed(),
        "a waiting job arms the session's waiter"
    );

    host.release("release");
    ended(&dispatcher, &first).await;
    ended(&dispatcher, &second).await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while manager.queue_waiter_armed() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the waiter ends once no job of the session waits");
}

/// A job that waits has its operation in the session's registry from the
/// submit on: registered, not started. It takes no place under the session's
/// limit while it waits (two jobs wait behind one holder of a limit of one,
/// and the first of them starts when the holder ends), and the queue pass
/// starts that same operation.
#[tokio::test]
async fn a_waiting_job_holds_a_registered_operation_that_has_not_started() {
    use meerkat_core::ops_lifecycle::OperationStatus;

    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let manager = dispatcher.shell_job_manager().expect("the shell's manager");
    let operation_of = |job: &str| {
        let manager = manager.clone();
        let job = crate::builtin::shell::JobId::from_string(job);
        async move {
            manager
                .ops_lifecycle_snapshot(&job)
                .await
                .expect("the job has an operation")
                .expect("the operation is registered")
        }
    };

    let holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let second = background_job(&dispatcher, "call-2", &holds_until("release-2")).await;
    let third = background_job(&dispatcher, "call-3", "echo third done").await;

    assert_eq!(operation_of(&holder).await.status, OperationStatus::Running);
    let waiting = operation_of(&second).await;
    assert_eq!(
        waiting.status,
        OperationStatus::Provisioning,
        "a waiting job's operation is registered and not started"
    );
    assert_eq!(
        operation_of(&third).await.status,
        OperationStatus::Provisioning
    );
    // The waiting jobs take no place and are not reported as running: a
    // foreground call is refused by the one job that runs.
    let error = manager
        .acquire_sync_slot()
        .await
        .expect_err("the holder fills the session's limit");
    let refusal = ShellCapacityRefusal::of(&error).expect("a typed refusal");
    assert_eq!((refusal.limit, refusal.running), (1, 1), "{error}");

    host.release("release");
    ended(&dispatcher, &holder).await;
    status_once(&dispatcher, &second, " running (").await;
    let started = operation_of(&second).await;
    assert_eq!(started.status, OperationStatus::Running);
    assert_eq!(
        started.id, waiting.id,
        "the queue pass starts the operation the submit registered"
    );
    assert_eq!(
        operation_of(&third).await.status,
        OperationStatus::Provisioning,
        "the job behind it still waits"
    );

    host.release("release-2");
    ended(&dispatcher, &second).await;
    let third_status = ended(&dispatcher, &third).await;
    assert_eq!(printed(&third_status), "third done", "{third_status}");
}

/// Two managers of one session share the session's registry, and the number
/// of waiting operations each judges with is read from that registry. After
/// one of them has started the waiting job, the other still judges the limit
/// as it is: the job that now runs fills the session's one place for both.
#[tokio::test]
async fn two_managers_of_one_session_judge_by_the_registry() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let limit_one = |config: &mut Limits| config.max_concurrent_processes = 1;
    let one = host.session(&session, registry.clone(), limit_one);
    let other = host.session(&session, registry.clone(), limit_one);

    let holder = background_job(&one, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(&one, "call-2", &holds_until("release-2")).await;
    // The other manager's shell job call runs its pass over the same queue.
    assert_eq!(listed(&other).await.len(), 2);

    host.release("release");
    ended(&one, &holder).await;
    status_once(&one, &waiting, " running (").await;

    for (name, dispatcher) in [("the one", &one), ("the other", &other)] {
        let manager = dispatcher.shell_job_manager().expect("the shell's manager");
        let error = match manager.acquire_sync_slot().await {
            Err(error) => error,
            Ok(_slot) => panic!("{name} manager admitted a second process under a limit of one"),
        };
        let refusal = ShellCapacityRefusal::of(&error).expect("a typed refusal");
        assert_eq!((refusal.limit, refusal.running), (1, 1), "{name}: {error}");
    }

    host.release("release-2");
    ended(&one, &waiting).await;
}

/// After a restart the session's registry may hold the operation of a job
/// that waits, registered and not started. A foreground call made before any
/// shell job call is judged with it: nothing runs, so the call is admitted.
#[tokio::test]
async fn a_foreground_call_is_admitted_while_only_waiting_operations_are_registered() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let limit_one = |config: &mut Limits| config.max_concurrent_processes = 1;
    let before = host.session(&session, registry.clone(), limit_one);

    // Another operation of the session holds the one place, so the job waits.
    let other = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: other.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: session.clone(),
            display_name: "another operation of the session".to_string(),
            source_label: "test".to_string(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        })
        .unwrap();
    registry.provisioning_succeeded(&other).unwrap();
    let waiting = background_job(&before, "call-1", "echo waited done").await;
    assert!(status(&before, &waiting).await.contains(" queued: "));

    // The process is gone, and the other operation ends while no tools of
    // the session exist. The registry survives, as a recovered one does: it
    // holds the waiting job's operation, not started, and nothing that runs.
    drop(before);
    registry
        .complete_operation(
            &other,
            OperationResult {
                id: other.clone(),
                content: String::new(),
                is_error: false,
                duration_ms: 0,
                tokens_used: 0,
            },
        )
        .unwrap();

    let after = host.session(&session, registry, limit_one);
    let foreground = try_call_as(
        &after,
        "call-2",
        "shell",
        json!({ "command": "echo foreground ran" }),
    )
    .await
    .expect("nothing runs in the session, so a foreground call fits");
    assert_eq!(printed(&foreground), "foreground ran", "{foreground}");

    // The job that waited starts at the session's next shell job call.
    let waited = ended(&after, &waiting).await;
    assert_eq!(printed(&waited), "waited done", "{waited}");
}

/// A waiting job whose stored specification cannot be read when its turn
/// comes cannot be started. It is not stepped over while it stays in the
/// queue: it ends, typed, and the job behind it starts. The pass that ends
/// it also ends the operation it held since its submit, with no shell call:
/// the session does not go on holding an operation for a job that is over.
#[tokio::test]
async fn a_waiting_job_whose_specification_cannot_be_read_ends_and_the_next_starts() {
    let host = Host::new();
    let dispatcher = host.new_session(|config| config.max_concurrent_processes = 1);
    let manager = dispatcher.shell_job_manager().expect("the shell's manager");
    let holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let unreadable = background_job(&dispatcher, "call-2", "touch second-started").await;
    let behind = background_job(
        &dispatcher,
        "call-3",
        "touch third-started; echo third done",
    )
    .await;

    let job_id = meerkat_jobs::JobId::new(unreadable.clone()).unwrap();
    let stored = host.jobs.get(&job_id).await.unwrap().expect("stored");
    let specification = stored
        .spec
        .runner_specification_ref
        .expect("a shell job stores its specification");
    host.blobs
        .delete(&meerkat_core::BlobId::new(specification.as_str()))
        .await
        .expect("the specification is removed");

    host.release("release");
    // No shell call is made until the job behind it has started: the
    // queue's waiter runs the pass.
    tokio::time::timeout(Duration::from_secs(20), async {
        while !host.has("third-started") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the job behind the unreadable one starts");

    let ended_job = host.jobs.get(&job_id).await.unwrap().expect("stored");
    assert_eq!(
        ended_job.terminal_result,
        Some(meerkat_jobs::JobTerminalResult::NeedsAttention {
            reason: meerkat_jobs::JobFailureCode::new("shell_runner_specification_unreadable")
                .unwrap(),
        }),
        "the job whose specification is gone ended, typed"
    );
    let operation = manager
        .ops_lifecycle_snapshot(&crate::builtin::shell::JobId::from_string(&unreadable))
        .await
        .expect("the job has an operation")
        .expect("the operation is registered");
    assert!(
        operation.terminal,
        "the ended job's operation is over with it: {operation:?}"
    );

    ended(&dispatcher, &holder).await;
    let behind_status = ended(&dispatcher, &behind).await;
    assert_eq!(printed(&behind_status), "third done", "{behind_status}");
    assert!(!host.has("second-started"));
}

/// Where nothing may wait, a job that the realm's limit refuses is stored
/// first and then ended as cancelled. If the store cannot end it, the answer
/// says so: the job is still stored as queued, and the call is not told that
/// a limit merely refused it. The job that holds the place is not touched by
/// that: its lease is renewed all the while, and it ends with its own output.
#[tokio::test]
async fn a_refused_job_that_cannot_be_ended_is_reported_as_stored() {
    let refuses_ends = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let switch = refuses_ends.clone();
    let host = Host::over(move |inner| {
        Arc::new(HostStore {
            inner,
            members: Vec::new(),
            judges_capacity: true,
            refuses_ends: switch,
        })
    });
    let no_queue = |config: &mut Limits| {
        config.jobs.max_concurrent_processes_per_realm = 1;
        config.jobs.max_queued_jobs = 0;
    };
    let one = host.new_session(no_queue);
    let other = host.new_session(no_queue);
    let holder = background_job(&one, "call-1", HOLDS_A_SLOT).await;
    let stored = host.jobs.list_all(8).await.expect("list the store's jobs");
    assert_eq!(stored.len(), 1, "staging: the store holds the holder alone");
    let holder_stored = stored[0].job_id.clone();
    let holder_revision = || async {
        host.jobs
            .get(&holder_stored)
            .await
            .expect("read the holder")
            .expect("the holder is stored")
            .revision
    };

    refuses_ends.store(true, std::sync::atomic::Ordering::SeqCst);
    let renewed_past = holder_revision().await;
    let refused = background(&other, "call-1", "touch refused-started")
        .await
        .expect_err("the realm's place is taken and nothing may wait");
    // The holder's attempt renews its lease through the same store. The
    // store stays as it is until one renewal has landed, so the time in
    // which it cannot end a job is never shorter than a heartbeat.
    tokio::time::timeout(Duration::from_secs(20), async {
        while holder_revision().await <= renewed_past {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the holder's lease is renewed while the store cannot end a job");
    refuses_ends.store(false, std::sync::atomic::Ordering::SeqCst);
    let refused = refused.to_string();
    assert!(
        refused.contains("could not be ended: it stays stored as queued"),
        "{refused}"
    );
    let jobs = listed(&other).await;
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0]["status"], "queued", "{jobs:?}");

    host.release("release");
    let holder_status = ended(&one, &holder).await;
    assert_eq!(printed(&holder_status), "first done", "{holder_status}");
    assert!(!host.has("refused-started"));
}

/// A job manager as a host's monitor route builds one for a session: it
/// serves no shell tool, counts in a registry of its own, and was given no
/// limits. It is not the manager the session's `shell` calls go through.
fn route_manager(host: &Host, session: &SessionId) -> Arc<crate::builtin::shell::JobManager> {
    let runtime = DurableShellJobRuntime::new(
        "plain-realm",
        session.clone(),
        host.jobs.clone(),
        host.blobs.clone(),
        Arc::new(NoProjection),
    )
    .unwrap();
    Arc::new(
        crate::builtin::shell::JobManager::new(sh_config(&host.root))
            .with_durable_job_runtime(runtime)
            .bind_canonical_async_ops(
                session.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            ),
    )
}

/// Only the manager that serves the session's shell tool judges the
/// session's queue. A host's monitor route builds a manager of its own for
/// the session and recovers its jobs at a start; that manager counts in
/// another registry and holds none of the session's limits, so its recovery
/// starts no waiting job: the job starts when the session's own slot is free.
#[tokio::test]
async fn a_manager_that_serves_no_shell_tool_starts_no_waiting_job() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let dispatcher = host.session(&session, registry, |config| {
        config.max_concurrent_processes = 1;
    });
    let holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let waiting = background_job(
        &dispatcher,
        "call-2",
        "touch second-started; echo second done",
    )
    .await;
    assert!(status(&dispatcher, &waiting).await.contains(" queued: "));

    // The route's manager recovers the session's jobs, as a host does for
    // its monitors at a start.
    let route = route_manager(&host, &session);
    let seen = route.list_jobs().await.expect("the route lists the jobs");
    assert_eq!(seen.len(), 2, "{seen:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !host.has("second-started"),
        "the session's one place is taken: a manager that is not the shell tool's starts nothing"
    );
    assert!(status(&dispatcher, &waiting).await.contains(" queued: "));

    host.release("release");
    ended(&dispatcher, &holder).await;
    let waited = ended(&dispatcher, &waiting).await;
    assert_eq!(printed(&waited), "second done", "{waited}");
}

/// A monitor counts under the realm's limit whoever started it. The store
/// counts the realm's running shell processes by what it holds, so a monitor
/// that a host's own route started, through a manager that was given no
/// limits, takes a place: a session's background command waits for it.
#[tokio::test]
async fn a_monitor_started_by_a_hosts_route_takes_a_place_of_the_realm() {
    let host = Host::new();
    let watched = SessionId::new();
    let route = route_manager(&host, &watched);
    let monitor = route
        .spawn_monitor_for_call(
            "while [ ! -e release ]; do sleep 0.05; done",
            None,
            30,
            "route-monitor",
            crate::builtin::shell::MonitorStartOptions::default(),
        )
        .await
        .expect("the host's route starts a monitor");

    let dispatcher = host.new_session(|config| config.jobs.max_concurrent_processes_per_realm = 1);
    let receipt = background(&dispatcher, "call-1", "echo job done")
        .await
        .expect("the call waits for the realm's place");
    let waiting = job_of(&receipt);
    let receipt: Value = serde_json::from_str(&receipt).unwrap();
    assert_eq!(
        receipt["queue"],
        json!({ "scope": "realm", "limit": 1, "position": 1 }),
        "the monitor {monitor} holds the realm's one place"
    );

    host.release("release");
    let job_status = ended(&dispatcher, &waiting).await;
    assert_eq!(printed(&job_status), "job done", "{job_status}");
}

/// The ended operation of the shell job `job_id` in `registry`, found by the
/// name the shell registers a job's operation under.
async fn ended_operation(registry: &RuntimeOpsLifecycleRegistry, job_id: &str) -> OperationId {
    let name = format!("shell background job {job_id}");
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ended = registry
                .list_operations()
                .expect("the registry lists its operations")
                .into_iter()
                .find(|operation| operation.display_name == name && operation.terminal);
            if let Some(operation) = ended {
                break operation.id;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the operation of {job_id} never ended"))
}

/// A background job that waited for a slot is its operation's starter job
/// like a job that started at once: the session's own call asked for it, and
/// the tools that took that call start it. When it ends, the registry answers
/// that its end continues the agent that started it, as it answers for the
/// job that held the slot.
#[tokio::test]
async fn a_queued_jobs_end_wakes_its_starter_as_a_job_that_started_at_once_does() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let dispatcher = host.session(&session, registry.clone(), |config| {
        config.max_concurrent_processes = 1;
    });

    let at_once = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let queued = background_job(&dispatcher, "call-2", "echo queued done").await;
    assert!(
        status(&dispatcher, &queued).await.contains(" queued: "),
        "the second job waits for the session's one place"
    );

    host.release("release");
    let at_once_operation = ended_operation(&registry, &at_once).await;
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&at_once_operation)
            .expect("classify"),
        Some(OperationStarterJob {
            job_id: at_once.clone(),
        }),
        "the job that started at once continues its starter"
    );

    let queued_status = ended(&dispatcher, &queued).await;
    assert_eq!(printed(&queued_status), "queued done", "{queued_status}");
    let queued_operation = ended_operation(&registry, &queued).await;
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&queued_operation)
            .expect("classify"),
        Some(OperationStarterJob {
            job_id: queued.clone(),
        }),
        "the job that waited continues its starter as the job that started at once does"
    );
}

/// The session that took a waiting job's call is gone before the job starts,
/// and the session is built again: new tools over a registry of their own,
/// as a rebuilt session has. The new tools start the job, and it runs; the
/// registration that took its call is not theirs, so its end continues
/// nobody: it stays a report at the agent's next model request.
#[tokio::test]
async fn a_queued_job_started_by_a_rebuilt_sessions_tools_wakes_nobody() {
    let host = Host::new();
    let session = SessionId::new();
    let limit_one = |config: &mut Limits| config.max_concurrent_processes = 1;
    let before = host.session(
        &session,
        Arc::new(RuntimeOpsLifecycleRegistry::new()),
        limit_one,
    );
    let _holder = background_job(&before, "call-1", HOLDS_A_SLOT).await;
    let queued = background_job(&before, "call-2", "echo queued done").await;
    assert!(status(&before, &queued).await.contains(" queued: "));

    // The tools that took the call are gone, their registry with them.
    drop(before);
    let rebuilt_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let after = host.session(&session, rebuilt_registry.clone(), limit_one);
    let queued_status = ended(&after, &queued).await;
    assert_eq!(printed(&queued_status), "queued done", "{queued_status}");
    let queued_operation = ended_operation(&rebuilt_registry, &queued).await;
    assert_eq!(
        rebuilt_registry
            .classify_operation_starter_continuation(&queued_operation)
            .expect("classify"),
        None,
        "a registration that did not take the job's call holds no starter for it"
    );
    host.release("release");
}

/// A job that is cancelled while it waits never ran: no attempt observed its
/// end. The starter its call declared is withdrawn with it, and its end
/// continues nobody.
#[tokio::test]
async fn a_queued_job_cancelled_while_it_waits_wakes_nobody() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let dispatcher = host.session(&session, registry.clone(), |config| {
        config.max_concurrent_processes = 1;
    });

    let _holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let queued = background_job(&dispatcher, "call-2", "touch queued-started").await;
    assert!(status(&dispatcher, &queued).await.contains(" queued: "));

    call(&dispatcher, "shell_job_cancel", json!({ "job_id": queued })).await;
    let queued_operation = ended_operation(&registry, &queued).await;
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&queued_operation)
            .expect("classify"),
        None,
        "a job cancelled while it waited continues nobody"
    );
    host.release("release");
    assert!(!host.has("queued-started"), "the cancelled job never ran");
}

/// A waiting job that another door ends in the store (here the job service's
/// cancel, as a host's cancel of a job makes it) is in no queue any more,
/// and no attempt observes its end. The queue's pass closes it with no shell
/// call: its operation ends, and the starter its call declared is withdrawn,
/// so the session holds no operation and owes no turn for a job that is
/// over.
#[tokio::test]
async fn a_queued_job_that_another_door_cancels_is_closed_with_no_shell_call() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let dispatcher = host.session(&session, registry.clone(), |config| {
        config.max_concurrent_processes = 1;
    });

    let _holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let queued = background_job(&dispatcher, "call-2", "touch queued-started").await;
    assert!(status(&dispatcher, &queued).await.contains(" queued: "));

    // The host's door: the job service, not the session's shell.
    meerkat_jobs::DetachedJobService::new(host.jobs.clone())
        .request_cancel(&meerkat_jobs::JobId::new(queued.clone()).unwrap())
        .await
        .expect("the host cancels the waiting job");

    // No shell call is made from here on: the queue's own pass closes it.
    let queued_operation = ended_operation(&registry, &queued).await;
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&queued_operation)
            .expect("classify"),
        None,
        "a waiting job that another door cancelled continues nobody"
    );
    host.release("release");
    assert!(!host.has("queued-started"), "the cancelled job never ran");
}

/// A delivery that takes a moment, once, when it is told to: the step a
/// shell cancel takes right after its write to the store, with no lock held.
struct LingeringProjection(Arc<std::sync::atomic::AtomicBool>);

#[async_trait]
impl crate::builtin::shell::ShellJobDeliveryProjector for LingeringProjection {
    async fn project_job(&self, _job_id: &str) -> Result<(), String> {
        if self.0.swap(false, std::sync::atomic::Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        Ok(())
    }
}

/// The shell's own cancel of a waiting job and the queue's pass meet. The
/// cancel's write to the store is what wakes the pass, and the cancel has
/// more to do after that write, the first of it with no lock held. Here that
/// step takes a moment, so the pass finds the job ended and closes it first.
/// The cancel then finds the job's operation over: it answers that the job
/// is cancelled, with no error, and the end is applied once.
#[tokio::test]
async fn a_cancel_of_a_waiting_job_that_the_queues_pass_closes_first_answers_cancelled() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let lingers = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // The session's tools as `Host::session` builds them, over a delivery
    // that can linger.
    let mut config = sh_config(&host.root);
    config.max_concurrent_processes = 1;
    let runtime = DurableShellJobRuntime::new(
        "plain-realm",
        session.clone(),
        host.jobs.clone(),
        host.blobs.clone(),
        Arc::new(LingeringProjection(lingers.clone())),
    )
    .unwrap()
    .with_job_limits(ShellJobLimits::default());
    let dispatcher = CompositeDispatcher::new_with_ops_lifecycle_and_durable_shell(
        Arc::new(MemoryTaskStore::new()),
        &enabling(&[
            "shell",
            "shell_job_status",
            "shell_jobs",
            "shell_job_cancel",
        ]),
        None,
        Some(config),
        None,
        Some(session.to_string()),
        Some(registry.clone()),
        Some(runtime),
    )
    .expect("composite dispatcher");

    let _holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let queued = background_job(&dispatcher, "call-2", "touch queued-started").await;
    assert!(status(&dispatcher, &queued).await.contains(" queued: "));

    lingers.store(true, std::sync::atomic::Ordering::SeqCst);
    let cancel = try_call_as(
        &dispatcher,
        "call-3",
        "shell_job_cancel",
        json!({ "job_id": queued }),
    );
    tokio::pin!(cancel);
    // The pass closes the job while the cancel still waits for the store's
    // answer to its own write.
    let queued_operation = tokio::select! {
        answered = &mut cancel => {
            panic!("the cancel was answered before the pass had closed the job: {answered:?}")
        }
        operation = ended_operation(&registry, &queued) => operation,
    };
    let answer = cancel.await;
    lingers.store(false, std::sync::atomic::Ordering::SeqCst);
    let answer = answer.expect("the cancel of a waiting job answers with no error");
    assert!(
        answer.contains("cancelled"),
        "the cancel says the job is cancelled: {answer}"
    );

    let ends = registry
        .completion_feed()
        .map(|feed| {
            feed.list_since(0)
                .entries
                .iter()
                .filter(|entry| entry.operation_id == queued_operation)
                .count()
        })
        .unwrap_or_default();
    assert_eq!(ends, 1, "the job's end is on the session's feed once");
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&queued_operation)
            .expect("classify"),
        None,
        "a job cancelled while it waited continues nobody"
    );
    host.release("release");
    assert!(!host.has("queued-started"), "the cancelled job never ran");
}

/// A waiting job whose process cannot be started when its turn comes ends as
/// failed. No call is left to return that failure, as the call of a job that
/// starts at once returns it: the job keeps the starter its call declared,
/// and its end continues the agent that asked for it.
#[tokio::test]
async fn a_queued_job_whose_process_cannot_be_started_wakes_its_starter() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let dispatcher = host.session(&session, registry.clone(), |config| {
        config.max_concurrent_processes = 1;
    });
    std::fs::create_dir(host.root.join("gone")).unwrap();

    let holder = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    let queued = job_of(
        &try_call_as(
            &dispatcher,
            "call-2",
            "shell",
            json!({
                "command": "touch ../queued-started",
                "background": true,
                "working_dir": "gone",
            }),
        )
        .await
        .expect("the second call waits"),
    );
    assert!(status(&dispatcher, &queued).await.contains(" queued: "));
    // The directory the job was to run in is gone when its turn comes.
    std::fs::remove_dir(host.root.join("gone")).unwrap();

    host.release("release");
    ended(&dispatcher, &holder).await;
    let queued_operation = ended_operation(&registry, &queued).await;
    assert!(!host.has("queued-started"), "the job's command never ran");
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&queued_operation)
            .expect("classify"),
        Some(OperationStarterJob {
            job_id: queued.clone(),
        }),
        "a waiting job that failed to start continues its starter"
    );
}

/// A step of a job's end that a row can hold. A caller that comes to it
/// while it is held waits there until the row lets it go on, and the row is
/// told that a caller has arrived. Nothing here waits on a clock.
struct Held {
    /// How many callers are still to be held.
    callers: std::sync::Mutex<usize>,
    arrived: tokio::sync::Notify,
    open: tokio::sync::watch::Sender<bool>,
}

impl Held {
    fn new() -> Arc<Self> {
        let (open, _) = tokio::sync::watch::channel(true);
        Arc::new(Self {
            callers: std::sync::Mutex::new(0),
            arrived: tokio::sync::Notify::new(),
            open,
        })
    }

    /// Hold the next `callers` callers that come to the step.
    fn hold(&self, callers: usize) {
        *self.callers.lock().unwrap() = callers;
        self.open.send_replace(false);
    }

    /// Let every held caller go on, and hold no more.
    fn release(&self) {
        *self.callers.lock().unwrap() = 0;
        self.open.send_replace(true);
    }

    /// A caller has come to the step and is held there.
    async fn arrived(&self) {
        self.arrived.notified().await;
    }

    /// The step itself.
    async fn pass(&self) {
        {
            let mut callers = self.callers.lock().unwrap();
            if *callers == 0 {
                return;
            }
            *callers -= 1;
        }
        let mut open = self.open.subscribe();
        self.arrived.notify_one();
        while !*open.borrow_and_update() {
            if open.changed().await.is_err() {
                return;
            }
        }
    }
}

/// A delivery a row can hold: the step every party takes before it applies
/// a job's end to the session's registry.
struct HeldDelivery(Arc<Held>);

#[async_trait]
impl crate::builtin::shell::ShellJobDeliveryProjector for HeldDelivery {
    async fn project_job(&self, _job_id: &str) -> Result<(), String> {
        self.0.pass().await;
        Ok(())
    }
}

/// A blob store whose reads a row can hold. The read of a job's stored
/// specification is what the shell awaits when it turns a stored end into
/// the status it applies.
struct HeldReads {
    inner: Arc<dyn BlobStore>,
    held: Arc<Held>,
}

#[async_trait]
impl BlobStore for HeldReads {
    async fn put_image(
        &self,
        media_type: &str,
        data: &str,
    ) -> Result<meerkat_core::BlobRef, meerkat_core::BlobStoreError> {
        self.inner.put_image(media_type, data).await
    }

    async fn put_artifact(
        &self,
        media_type: &str,
        data: &str,
    ) -> Result<meerkat_core::BlobRef, meerkat_core::BlobStoreError> {
        self.inner.put_artifact(media_type, data).await
    }

    async fn get(
        &self,
        blob_id: &meerkat_core::BlobId,
    ) -> Result<meerkat_core::BlobPayload, meerkat_core::BlobStoreError> {
        self.held.pass().await;
        self.inner.get(blob_id).await
    }

    async fn delete(
        &self,
        blob_id: &meerkat_core::BlobId,
    ) -> Result<(), meerkat_core::BlobStoreError> {
        self.inner.delete(blob_id).await
    }

    fn is_persistent(&self) -> bool {
        self.inner.is_persistent()
    }

    fn max_blob_bytes(&self) -> Option<u64> {
        self.inner.max_blob_bytes()
    }
}

/// The tools of `session` as `Host::session` builds them, with one place for
/// a running process, over the blob store and the delivery a row gives them.
fn tools_over(
    host: &Host,
    session: &SessionId,
    registry: Arc<RuntimeOpsLifecycleRegistry>,
    blobs: Arc<dyn BlobStore>,
    delivery: Arc<dyn crate::builtin::shell::ShellJobDeliveryProjector>,
) -> CompositeDispatcher {
    let mut config = sh_config(&host.root);
    config.max_concurrent_processes = 1;
    let runtime = DurableShellJobRuntime::new(
        "plain-realm",
        session.clone(),
        host.jobs.clone(),
        blobs,
        delivery,
    )
    .unwrap()
    .with_job_limits(ShellJobLimits::default());
    CompositeDispatcher::new_with_ops_lifecycle_and_durable_shell(
        Arc::new(MemoryTaskStore::new()),
        &enabling(&[
            "shell",
            "shell_job_status",
            "shell_jobs",
            "shell_job_cancel",
        ]),
        None,
        Some(config),
        None,
        Some(session.to_string()),
        Some(registry),
        Some(runtime),
    )
    .expect("composite dispatcher")
}

/// How often the end of `operation` is on the session's feed.
fn ends_on_the_feed(registry: &RuntimeOpsLifecycleRegistry, operation: &OperationId) -> usize {
    registry
        .completion_feed()
        .map(|feed| {
            feed.list_since(0)
                .entries
                .iter()
                .filter(|entry| entry.operation_id == *operation)
                .count()
        })
        .unwrap_or_default()
}

/// A shell job call meets a job's own end. The job's worker has written the
/// end to the store and has its delivery still to make; a status call of the
/// session runs its recovery pass, finds the ended job, reads its operation
/// as not over and goes to read the job's stored specification. While it
/// reads, the worker applies the end. The call must then find the operation
/// over: it answers the job's status, the end is on the feed once, and the
/// job still continues the agent that started it, as its worker left it.
#[tokio::test]
async fn a_status_call_that_meets_a_jobs_own_end_answers_the_status() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let delivery = Held::new();
    let read = Held::new();
    let dispatcher = tools_over(
        &host,
        &session,
        registry.clone(),
        Arc::new(HeldReads {
            inner: host.blobs.clone(),
            held: read.clone(),
        }),
        Arc::new(HeldDelivery(delivery.clone())),
    );

    let job = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    status_once(&dispatcher, &job, " running (").await;

    // The worker ends the job in the store and is held at its delivery.
    delivery.hold(1);
    host.release("release");
    tokio::time::timeout(Duration::from_secs(20), delivery.arrived())
        .await
        .expect("the job's worker comes to its delivery");

    // The status call's pass reads the operation as not over and is held at
    // the read of the job's specification.
    read.hold(1);
    let status_call = try_call_as(
        &dispatcher,
        "call-2",
        "shell_job_status",
        json!({ "job_id": job }),
    );
    tokio::pin!(status_call);
    tokio::select! {
        answered = &mut status_call => {
            panic!("the status call was answered before its pass read the job: {answered:?}")
        }
        () = read.arrived() => {}
    }

    // The worker applies the end, then the pass goes on.
    delivery.release();
    let operation = ended_operation(&registry, &job).await;
    read.release();
    let answer = status_call
        .await
        .expect("a status call that meets the job's own end answers with no error");
    assert_eq!(printed(&answer), "first done", "{answer}");
    assert_eq!(
        ends_on_the_feed(&registry, &operation),
        1,
        "the job's end is on the session's feed once"
    );
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&operation)
            .expect("classify"),
        Some(OperationStarterJob {
            job_id: job.clone(),
        }),
        "the end its worker applied continues the agent that started the job"
    );
}

/// Two shell job calls of one session meet over one end, through two
/// managers of the session that share its registry: the session's tools
/// cancel a waiting job, and a status read through the session's other
/// manager finds the cancelled job, reads its operation as not over and goes
/// to read the job's specification. While it reads, the end is applied on
/// the first manager's side. The read must then find the operation over: it
/// answers the cancelled job's status and not a refusal, and the end is on
/// the feed once.
#[tokio::test]
async fn a_status_read_through_another_manager_that_meets_a_cancel_answers_the_status() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let delivery = Held::new();
    let read = Held::new();
    let one = tools_over(
        &host,
        &session,
        registry.clone(),
        host.blobs.clone(),
        Arc::new(HeldDelivery(delivery.clone())),
    );
    let other = tools_over(
        &host,
        &session,
        registry.clone(),
        Arc::new(HeldReads {
            inner: host.blobs.clone(),
            held: read.clone(),
        }),
        Arc::new(NoProjection),
    );

    let _holder = background_job(&one, "call-1", HOLDS_A_SLOT).await;
    let queued = background_job(&one, "call-2", "touch queued-started").await;
    assert!(status(&one, &queued).await.contains(" queued: "));

    // The cancel writes the job's end to the store. Whoever of the first
    // manager's side comes to apply it (the cancel itself, or the queue's
    // pass that the write wakes) is held at its delivery.
    delivery.hold(usize::MAX);
    let cancel = try_call_as(
        &one,
        "call-3",
        "shell_job_cancel",
        json!({ "job_id": queued }),
    );
    tokio::pin!(cancel);
    tokio::select! {
        answered = &mut cancel => {
            panic!("the cancel was answered before its end was held: {answered:?}")
        }
        () = delivery.arrived() => {}
    }

    // The other manager's read finds the ended job, reads its operation as
    // not over and is held at the read of the job's specification.
    read.hold(1);
    let status_read = try_call_as(
        &other,
        "call-4",
        "shell_job_status",
        json!({ "job_id": queued }),
    );
    tokio::pin!(status_read);
    tokio::select! {
        answered = &mut status_read => {
            panic!("the status read was answered before its pass read the job: {answered:?}")
        }
        () = read.arrived() => {}
    }

    // The end is applied on the first manager's side, then the read goes on.
    delivery.release();
    let cancelled = cancel
        .await
        .expect("the cancel of a waiting job answers with no error");
    assert!(cancelled.contains("cancelled"), "{cancelled}");
    let operation = ended_operation(&registry, &queued).await;
    read.release();
    let answer = status_read
        .await
        .expect("a status read that meets an end another manager applied answers with no error");
    assert!(
        answer
            .lines()
            .next()
            .unwrap_or_default()
            .contains("cancelled"),
        "the read answers the cancelled job's status: {answer}"
    );
    assert_eq!(
        ends_on_the_feed(&registry, &operation),
        1,
        "the job's end is on the session's feed once"
    );
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&operation)
            .expect("classify"),
        None,
        "a job cancelled while it waited continues nobody"
    );
    host.release("release");
    assert!(!host.has("queued-started"), "the cancelled job never ran");
}

/// A running job of the agent's own is cancelled. Its attempt commits the
/// cancellation in the store and has its delivery still to make when a
/// status read of the session runs its recovery pass, finds the cancelled
/// job and applies the end first. The end is the attempt's own write (the
/// stored job says so: an attempt was claimed and its lease had not run
/// out), so the job continues the agent that started it, exactly as when
/// its worker applies the end itself. Which of the two comes first decides
/// nothing. With `through_another_manager` the read is made through a
/// second job manager of the session over the same registry, which holds
/// nothing of the attempt.
async fn a_pass_applies_a_running_jobs_cancelled_end_first(through_another_manager: bool) {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let delivery = Held::new();
    let tools = tools_over(
        &host,
        &session,
        registry.clone(),
        host.blobs.clone(),
        Arc::new(HeldDelivery(delivery.clone())),
    );
    let other = tools_over(
        &host,
        &session,
        registry.clone(),
        host.blobs.clone(),
        Arc::new(NoProjection),
    );
    let reader = if through_another_manager {
        &other
    } else {
        &tools
    };

    let job = background_job(&tools, "call-1", HOLDS_A_SLOT).await;
    status_once(&tools, &job, " running (").await;

    // The cancel is requested. The job's attempt commits it in the store
    // and is held at its delivery, before it applies the end.
    delivery.hold(1);
    call_as(
        &tools,
        "call-2",
        "shell_job_cancel",
        json!({ "job_id": job }),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(20), delivery.arrived())
        .await
        .expect("the job's attempt comes to its delivery");
    assert_eq!(
        stored_job(&host, &job).await.terminal_result,
        Some(meerkat_jobs::JobTerminalResult::Cancelled),
        "the attempt committed the cancellation"
    );

    // A status read's pass finds the cancelled job and applies its end,
    // while the attempt is still held.
    let answer = call_as(
        reader,
        "call-3",
        "shell_job_status",
        json!({ "job_id": job }),
    )
    .await;
    assert!(
        answer
            .lines()
            .next()
            .unwrap_or_default()
            .contains("cancelled"),
        "the read answers the cancelled job's status: {answer}"
    );
    let operation = ended_operation(&registry, &job).await;
    delivery.release();

    assert_eq!(
        ends_on_the_feed(&registry, &operation),
        1,
        "the job's end is on the session's feed once"
    );
    assert_eq!(
        registry
            .classify_operation_starter_continuation(&operation)
            .expect("classify"),
        Some(OperationStarterJob {
            job_id: job.clone(),
        }),
        "a running job's committed cancellation continues the agent that started it, whoever applies it"
    );
}

#[tokio::test]
async fn a_cancelled_running_job_continues_its_starter_when_a_pass_applies_its_end_first() {
    a_pass_applies_a_running_jobs_cancelled_end_first(false).await;
}

#[tokio::test]
async fn a_cancelled_running_job_continues_its_starter_when_another_managers_pass_applies_its_end_first()
 {
    a_pass_applies_a_running_jobs_cancelled_end_first(true).await;
}

/// A delivery a row can hold, which also counts the acknowledgements made
/// through it.
struct CountedDelivery {
    held: Arc<Held>,
    acknowledged: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl crate::builtin::shell::ShellJobDeliveryProjector for CountedDelivery {
    async fn project_job(&self, _job_id: &str) -> Result<(), String> {
        self.held.pass().await;
        Ok(())
    }

    async fn acknowledge_applied(&self, _job_id: &str) -> Result<(), String> {
        self.acknowledged
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

/// Collects the message of every warning and error logged on this thread
/// while it is the thread's subscriber.
struct Warnings(Arc<std::sync::Mutex<Vec<String>>>);

impl tracing::Subscriber for Warnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        self.0.lock().unwrap().push(message.0);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// Exercise one callsite from a thread with no subscriber before the capture
/// reaches it, as another test in the same process can do.
fn warning_capture_canary() {
    tracing::warn!("warning capture canary");
}

fn collect_warnings(
    warnings: Arc<std::sync::Mutex<Vec<String>>>,
) -> (tracing::Dispatch, tracing::subscriber::DefaultGuard) {
    // With two registered dispatches, a callsite first reached on another
    // thread asks both subscribers instead of inheriting that thread's silence.
    let anchor = tracing::Dispatch::new(Warnings(Arc::default()));
    let collecting = tracing::subscriber::set_default(Warnings(warnings.clone()));
    std::thread::spawn(warning_capture_canary)
        .join()
        .expect("the thread without a subscriber reaches the callsite");
    warning_capture_canary();
    assert_eq!(
        *warnings.lock().unwrap(),
        vec!["warning capture canary".to_string()],
        "the capture sees a callsite first reached without a subscriber"
    );
    warnings.lock().unwrap().clear();
    (anchor, collecting)
}

/// The other side of a job's end that a pass applies first: the job's own
/// worker. It comes to apply the end after the pass has applied and
/// acknowledged it. The worker must read the operation as over, apply
/// nothing, and say nothing: the end is applied, so there is nothing for an
/// operator to look into. It acknowledges the delivery as it does after its
/// own apply, which changes nothing a second time.
#[tokio::test]
async fn a_worker_whose_end_a_pass_applied_first_warns_of_nothing() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let delivery = Held::new();
    let acknowledged = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let dispatcher = tools_over(
        &host,
        &session,
        registry.clone(),
        host.blobs.clone(),
        Arc::new(CountedDelivery {
            held: delivery.clone(),
            acknowledged: acknowledged.clone(),
        }),
    );

    let job = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    status_once(&dispatcher, &job, " running (").await;

    // The worker ends the job in the store and is held at its delivery.
    delivery.hold(1);
    host.release("release");
    tokio::time::timeout(Duration::from_secs(20), delivery.arrived())
        .await
        .expect("the job's worker comes to its delivery");

    // A status call's pass applies the end and acknowledges it.
    let answer = call_as(
        &dispatcher,
        "call-2",
        "shell_job_status",
        json!({ "job_id": job }),
    )
    .await;
    assert_eq!(printed(&answer), "first done", "{answer}");
    let operation = ended_operation(&registry, &job).await;
    assert_eq!(
        acknowledged.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the pass acknowledged the delivery"
    );

    // The worker goes on, with every warning it logs collected.
    let warnings = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (_anchor, _collecting) = collect_warnings(warnings.clone());
    delivery.release();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if acknowledged.load(std::sync::atomic::Ordering::SeqCst) >= 2
                || !warnings.lock().unwrap().is_empty()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the worker comes to the end of its settlement");

    assert_eq!(
        *warnings.lock().unwrap(),
        Vec::<String>::new(),
        "the worker warns of an end that is applied"
    );
    assert_eq!(
        acknowledged.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the worker acknowledged the delivery after it read the operation as over"
    );
    assert_eq!(
        ends_on_the_feed(&registry, &operation),
        1,
        "the job's end is on the session's feed once"
    );
}

/// The other order in which a worker finds its job's operation over: the
/// registration that started the job is torn down while the job still runs,
/// and the teardown ends the operation. No party has applied the job's end.
/// When the job ends, its worker must not take that for an applied end: its
/// apply is refused and reported, as it always was, and it acknowledges
/// nothing, so the delivery of the job's end stays pending for the
/// session's next build.
#[tokio::test]
async fn a_worker_whose_registration_was_torn_down_acknowledges_nothing() {
    let host = Host::new();
    let session = SessionId::new();
    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let acknowledged = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let dispatcher = tools_over(
        &host,
        &session,
        registry.clone(),
        host.blobs.clone(),
        Arc::new(CountedDelivery {
            held: Held::new(),
            acknowledged: acknowledged.clone(),
        }),
    );

    let job = background_job(&dispatcher, "call-1", HOLDS_A_SLOT).await;
    status_once(&dispatcher, &job, " running (").await;

    // The registration is torn down with the job live: the job's operation
    // is over, ended by the teardown.
    registry
        .terminate_owner("the session's registration is torn down".to_string())
        .expect("tear the registration down");
    let operation = ended_operation(&registry, &job).await;
    assert_eq!(
        registry
            .snapshot(&operation)
            .expect("read the operation")
            .map(|snapshot| snapshot.status),
        Some(meerkat_core::ops_lifecycle::OperationStatus::Terminated),
        "staging: the teardown ended the operation"
    );

    // The job ends; its worker comes to apply the end.
    let warnings = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (_anchor, _collecting) = collect_warnings(warnings.clone());
    host.release("release");
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if acknowledged.load(std::sync::atomic::Ordering::SeqCst) >= 1
                || !warnings.lock().unwrap().is_empty()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the worker comes to the end of its settlement");

    assert_eq!(
        *warnings.lock().unwrap(),
        vec!["runtime delivery committed but completion projection remains pending".to_string()],
        "the worker reports the end it could not apply"
    );
    assert_eq!(
        acknowledged.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the worker acknowledged a delivery whose end no party applied"
    );
}
