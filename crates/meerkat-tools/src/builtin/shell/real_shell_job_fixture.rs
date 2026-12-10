//! The durable job manager under the job tools' ignored real-shell rows
//! (feature `integration-real-tests`).
//!
//! A background launch needs a canonical session, an operation registry and
//! durable job and blob stores. A manager without them refuses the launch
//! ("detached shell requires canonical session, operation, and durable
//! storage binding"), which the default-lane rows
//! `operation_binding_without_durable_storage_rejects_background_shell` and
//! `test_shell_job_cancel_tool_requires_durable_runtime` require. The rows
//! that launch a real job therefore build the manager here.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;

use super::config::ShellConfig;
use super::job_manager::JobManager;
use super::types::{JobId, JobStatus};
use super::{DurableShellJobRuntime, ShellJobDeliveryProjector};

/// A delivery projection that accepts every job: these rows need durable
/// stores, not a session to deliver a job's end into.
struct AcceptingDeliveryProjection;

#[async_trait::async_trait]
impl ShellJobDeliveryProjector for AcceptingDeliveryProjection {
    async fn project_job(&self, _job_id: &str) -> Result<(), String> {
        Ok(())
    }
}

/// A job manager on `sh` with its own stores, and the directory that holds
/// them: the stores are gone when this is dropped.
pub(super) struct RealShellJobs {
    pub(super) manager: Arc<JobManager>,
    _stores: TempDir,
}

/// How long a row waits for a job to leave a status. A job of these rows
/// starts and ends within a second on an idle host; the bound is for a
/// loaded one.
const STATUS_WAIT: Duration = Duration::from_secs(30);

impl RealShellJobs {
    /// A manager whose shell is `sh`, bound to a new session, an operation
    /// registry and durable stores in a directory of its own. The project
    /// root is a directory beside the stores, so a job's files and the
    /// stores' files do not share one.
    pub(super) fn on_sh() -> Self {
        let stores = TempDir::new().unwrap();
        let work = stores.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let mut config = ShellConfig::with_project_root(work.canonicalize().unwrap());
        config.shell = "sh".to_string();

        let session_id = meerkat_core::types::SessionId::new();
        let job_store: Arc<dyn meerkat_jobs::DetachedJobStore> = Arc::new(
            meerkat_jobs::SqliteDetachedJobStore::open(stores.path().join("jobs.db")).unwrap(),
        );
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(stores.path().join("blobs")));
        let durable = DurableShellJobRuntime::new(
            "test-realm",
            session_id.clone(),
            job_store,
            blob_store,
            Arc::new(AcceptingDeliveryProjection),
        )
        .unwrap();
        let registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let manager = Arc::new(
            JobManager::new(config)
                .bind_canonical_async_ops(session_id, registry)
                .with_durable_job_runtime(durable),
        );
        Self {
            manager,
            _stores: stores,
        }
    }

    /// The job's first status for which `waiting` is false. Panics when the
    /// job is still in a waiting status after [`STATUS_WAIT`], with the last
    /// status read.
    pub(super) async fn status_past(
        &self,
        job_id: &JobId,
        waiting: impl Fn(&JobStatus) -> bool,
    ) -> JobStatus {
        let started = std::time::Instant::now();
        loop {
            let status = self
                .manager
                .get_status(job_id)
                .await
                .unwrap()
                .unwrap()
                .status;
            if !waiting(&status) {
                return status;
            }
            assert!(
                started.elapsed() < STATUS_WAIT,
                "job {job_id} is still {status:?} after {STATUS_WAIT:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The job's status once a worker has claimed it: the first that is not
    /// `Queued`.
    pub(super) async fn claimed_status(&self, job_id: &JobId) -> JobStatus {
        self.status_past(job_id, |status| matches!(status, JobStatus::Queued))
            .await
    }

    /// The job's terminal status: the first that is neither `Queued` nor
    /// `Running`.
    pub(super) async fn terminal_status(&self, job_id: &JobId) -> JobStatus {
        self.status_past(job_id, |status| {
            matches!(status, JobStatus::Queued | JobStatus::Running { .. })
        })
        .await
    }
}
