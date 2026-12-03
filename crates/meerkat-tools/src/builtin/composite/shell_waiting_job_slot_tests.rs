//! A background shell job that waited for a slot under a limit, in a session
//! with named secret slots, through the dispatcher an agent calls.
//!
//! Every value here is a synthetic canary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::shell_beside_file_tools_tests::{
    NoProjection, call, enabling, ended, job_of, printed, sh_config, try_call_as,
};
use super::*;
use crate::builtin::MemoryTaskStore;
use meerkat_core::auth::{
    ShellSecretSlotCustody, ShellSecretSlotName, ShellSecretSlotRefusal, ShellSecretSlotValues,
};
use meerkat_jobs::{DetachedJobStore, JobTerminalResult};
use meerkat_runtime::RuntimeOpsLifecycleRegistry;
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::Mutex;

/// Holds the session's one place until the file `release` exists.
const HOLDS_THE_PLACE: &str = "while [ ! -e release ]; do sleep 0.05; done; echo first done";
/// Leaves a mark that it ran, and says whether the host's `HOME` reached it
/// and how long the value of `ROW_SLOT` is.
const SHOWS_ITS_ENVIRONMENT: &str =
    "printf ran > second-started; printf 'home:%s slot:%s\\n' \"${HOME+set}\" \"${#ROW_SLOT}\"";

/// The host's own store in these rows: one value for every slot it is asked
/// for, which a row can change.
struct HostStore(Mutex<String>);

impl HostStore {
    fn holding(value: &str) -> Arc<Self> {
        Arc::new(Self(Mutex::new(value.to_owned())))
    }

    fn rotate(&self, value: &str) {
        *self.0.lock().unwrap() = value.to_owned();
    }
}

#[async_trait]
impl ShellSecretSlotCustody for HostStore {
    async fn resolve(
        &self,
        slots: &BTreeSet<ShellSecretSlotName>,
    ) -> Result<ShellSecretSlotValues, ShellSecretSlotRefusal> {
        let mut values = ShellSecretSlotValues::new();
        for slot in slots {
            values.insert(slot, self.0.lock().unwrap().clone());
        }
        Ok(values)
    }
}

/// The grant of `ROW_SLOT` over `store`, with the host's `PATH` let through.
fn granting(store: &Arc<HostStore>) -> ShellSecretSlots {
    ShellSecretSlots {
        declared: BTreeSet::from([ShellSecretSlotName::parse("ROW_SLOT").unwrap()]),
        inherit: BTreeSet::from(["PATH".to_owned()]),
        custody: Some(store.clone() as Arc<dyn ShellSecretSlotCustody>),
    }
}

/// One host: a job store, a project root and one session whose shell has
/// room for one process.
struct Host {
    _temp: tempfile::TempDir,
    root: PathBuf,
    jobs: Arc<dyn DetachedJobStore>,
    blobs: Arc<dyn BlobStore>,
    session: SessionId,
}

impl Host {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("work");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let jobs: Arc<dyn DetachedJobStore> = Arc::new(
            meerkat_jobs::SqliteDetachedJobStore::open(temp.path().join("jobs.db")).unwrap(),
        );
        let blobs: Arc<dyn BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(temp.path().join("blobs")));
        Self {
            _temp: temp,
            root,
            jobs,
            blobs,
            session: SessionId::new(),
        }
    }

    /// The session's tools as this host process builds them when the host's
    /// policy grants the session `slots`.
    fn tools(&self, slots: ShellSecretSlots) -> CompositeDispatcher {
        let mut config = sh_config(&self.root);
        config.max_concurrent_processes = 1;
        let runtime = DurableShellJobRuntime::new(
            "plain-realm",
            self.session.clone(),
            self.jobs.clone(),
            self.blobs.clone(),
            Arc::new(NoProjection),
        )
        .unwrap();
        CompositeDispatcher::new_with_ops_lifecycle_durable_shell_and_secret_slots(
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
            Some(self.session.to_string()),
            Some(Arc::new(RuntimeOpsLifecycleRegistry::new())),
            Some(runtime),
            slots,
        )
        .expect("composite dispatcher")
    }
}

/// The job of a background call the session's tools admitted.
async fn background_job(
    dispatcher: &dyn AgentToolDispatcher,
    call_id: &str,
    command: &str,
) -> String {
    job_of(
        &try_call_as(
            dispatcher,
            call_id,
            "shell",
            json!({ "command": command, "background": true }),
        )
        .await
        .unwrap_or_else(|error| panic!("background call {call_id} was refused: {error}")),
    )
}

/// A job that waited for a place starts as its launch would at that moment:
/// from an environment emptied of the host's, with the slot's value as the
/// host's custody holds it then, not as it was when the call was made.
#[tokio::test]
async fn a_waiting_job_starts_with_its_sessions_slot_as_custody_holds_it_then() {
    let host = Host::new();
    let store = HostStore::holding("waiting-job-canary-1");
    let tools = host.tools(granting(&store));

    let first = background_job(&tools, "call-1", HOLDS_THE_PLACE).await;
    let waiting = background_job(&tools, "call-2", SHOWS_ITS_ENVIRONMENT).await;
    let queued = call(&tools, "shell_job_status", json!({ "job_id": waiting })).await;
    assert!(queued.contains(" queued"), "the second job waits: {queued}");

    // The host's store rotates the value while the job waits.
    store.rotate("waiting-job-canary-rotated-22");
    std::fs::write(host.root.join("release"), "").unwrap();
    let first_status = ended(&tools, &first).await;
    assert_eq!(printed(&first_status), "first done", "{first_status}");

    let status = ended(&tools, &waiting).await;
    assert_eq!(
        printed(&status),
        format!("home: slot:{}", "waiting-job-canary-rotated-22".len()),
        "the waiting job ran from an emptied environment with the value read at its start: \
         {status}"
    );
}

/// A job that waited under a slot is not started once its session's tools no
/// longer hold that slot. Built again by the same host process without the
/// grant, they end it as failed to start, with the code that says why, and
/// its command never runs from another environment.
#[tokio::test]
async fn a_waiting_job_stored_under_a_slot_its_session_no_longer_holds_ends_and_never_runs() {
    let host = Host::new();
    let store = HostStore::holding("waiting-job-canary-1");
    let before = host.tools(granting(&store));
    let _holder = background_job(&before, "call-1", HOLDS_THE_PLACE).await;
    let waiting = background_job(&before, "call-2", SHOWS_ITS_ENVIRONMENT).await;
    let queued = call(&before, "shell_job_status", json!({ "job_id": waiting })).await;
    assert!(queued.contains(" queued"), "the second job waits: {queued}");
    drop(before);

    // The session's tools are built again, and the host's policy grants the
    // session nothing now. Their first shell job call judges the waiting job.
    let after = host.tools(ShellSecretSlots::default());
    let told = ended(&after, &waiting).await;
    let stored = host
        .jobs
        .get(&meerkat_jobs::JobId::new(waiting.clone()).unwrap())
        .await
        .unwrap()
        .expect("the waiting job is stored");
    assert!(
        matches!(
            &stored.terminal_result,
            Some(JobTerminalResult::Failed { code, .. })
                if code.as_str() == "shell_secret_slot_refused"
        ),
        "the job ended as failed to start, with the slot refusal's code: {:?} ({told})",
        stored.terminal_result
    );
    assert!(
        !host.root.join("second-started").exists(),
        "a job stored under a slot ran without it"
    );
    std::fs::write(host.root.join("release"), "").unwrap();
}
