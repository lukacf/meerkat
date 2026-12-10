//! Cross-domain composition for detached jobs.
//!
//! `DetachedJobMachine` owns execution, WorkGraph owns evidence/closure,
//! Schedule owns occurrence delivery, and MeerkatMachine owns explicit
//! per-session wait bindings.

use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::ops::OperationResult;
use meerkat_core::ops_lifecycle::{
    OperationKind, OperationSource, OperationSpec, OperationStatus, OperationTerminalOutcome,
    OpsLifecycleError, OpsLifecycleRegistry, OpsOwnerAdmission,
};
use meerkat_core::{OperationId, SessionId, ToolCredentialContextRef};
use meerkat_jobs::{
    CanonicalArgumentsHash, DetachedJobError, DetachedJobService, ExecutionIntentId,
    InteractionLineageId, JobReference, JobSpec, JobSubmissionKey, JobTerminalResult,
    OriginMemberId, RestartClass, RunnerIdentity, RunnerSpecificationRef, ToolIdentity,
};
use meerkat_schedule::{
    HostRunnable, HostRunnableError, HostRunnableInvocation, HostRunnableOutcome,
};
use meerkat_workgraph::{
    AddEvidenceRequest, WorkEvidenceRef, WorkGraphError, WorkGraphService, WorkItemRef,
};

use crate::{JobDeliveryApplication, JobDeliveryApplyError, JobDeliveryContent, JobDeliverySink};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum JobCompositionError {
    #[error(transparent)]
    Job(#[from] DetachedJobError),
    #[error(transparent)]
    WorkGraph(#[from] WorkGraphError),
    #[error(transparent)]
    Operations(#[from] OpsLifecycleError),
    #[error("detached job composition rejected input: {0}")]
    InvalidInput(String),
    #[error("detached job composition state is corrupt: {0}")]
    Corrupt(String),
    #[error("failed to encode detached job composition data: {0}")]
    Encode(String),
    /// The operations registry a job's end was to be told to is no longer
    /// its session's: the registration it belonged to was unregistered
    /// ([`OpsOwnerAdmission::Retired`]), or was discarded or removed without
    /// an unregister ([`OpsOwnerAdmission::Sealed`]). Nothing was told to a
    /// wait, so nothing may be acknowledged for one: the wait, if the
    /// session still has it, is in the registry of the registration the
    /// session has now.
    #[error(
        "the operations registry of the session is no longer live ({admission:?}); a job's end \
         is told to the registry of the session's registration now"
    )]
    RegistryNotLive { admission: OpsOwnerAdmission },
}

#[derive(Debug, Clone)]
pub struct ScheduledJobTemplate {
    realm_id: String,
    origin_session_id: SessionId,
    tool: ToolIdentity,
    runner: RunnerIdentity,
    restart_class: RestartClass,
    canonical_arguments_hash: CanonicalArgumentsHash,
    origin_member_id: Option<OriginMemberId>,
    runner_specification_ref: Option<RunnerSpecificationRef>,
    credential_context_refs: Vec<ToolCredentialContextRef>,
}

impl ScheduledJobTemplate {
    pub fn new(
        realm_id: impl Into<String>,
        origin_session_id: SessionId,
        tool: ToolIdentity,
        runner: RunnerIdentity,
        restart_class: RestartClass,
        canonical_arguments_hash: CanonicalArgumentsHash,
    ) -> Result<Self, JobCompositionError> {
        let realm_id = realm_id.into();
        validate_scope_component("scheduled job realm", &realm_id)?;
        Ok(Self {
            realm_id,
            origin_session_id,
            tool,
            runner,
            restart_class,
            canonical_arguments_hash,
            origin_member_id: None,
            runner_specification_ref: None,
            credential_context_refs: Vec::new(),
        })
    }

    pub fn with_origin_member_id(mut self, origin_member_id: OriginMemberId) -> Self {
        self.origin_member_id = Some(origin_member_id);
        self
    }

    pub fn with_runner_specification_ref(
        mut self,
        runner_specification_ref: RunnerSpecificationRef,
    ) -> Self {
        self.runner_specification_ref = Some(runner_specification_ref);
        self
    }

    pub fn with_credential_context_refs(
        mut self,
        credential_context_refs: Vec<ToolCredentialContextRef>,
    ) -> Self {
        self.credential_context_refs = credential_context_refs;
        self
    }

    fn spec_for(&self, invocation: &HostRunnableInvocation) -> Result<JobSpec, DetachedJobError> {
        let occurrence_id = invocation.occurrence_id.to_string();
        let mut spec = JobSpec::new(
            self.realm_id.clone(),
            self.origin_session_id.clone(),
            ExecutionIntentId::from_string(format!("schedule_occurrence:{occurrence_id}"))?,
            InteractionLineageId::from_string(format!("schedule_occurrence:{occurrence_id}"))?,
            self.tool.clone(),
            self.runner.clone(),
            self.restart_class,
            self.canonical_arguments_hash.clone(),
            JobSubmissionKey::new(format!("schedule_occurrence:{occurrence_id}"))?,
        );
        spec.origin_member_id = self.origin_member_id.clone();
        spec.runner_specification_ref = self.runner_specification_ref.clone();
        spec.credential_context_refs = self.credential_context_refs.clone();
        Ok(spec)
    }
}

/// Long-running schedule targets commit or re-ensure a job and immediately
/// complete their occurrence invocation.
#[derive(Debug, Clone)]
pub struct ScheduledDurableJobRunnable {
    jobs: DetachedJobService,
    template: ScheduledJobTemplate,
}

impl ScheduledDurableJobRunnable {
    pub fn new(jobs: DetachedJobService, template: ScheduledJobTemplate) -> Self {
        Self { jobs, template }
    }
}

#[async_trait]
impl HostRunnable for ScheduledDurableJobRunnable {
    async fn run(
        &self,
        invocation: HostRunnableInvocation,
    ) -> Result<HostRunnableOutcome, HostRunnableError> {
        let spec =
            self.template
                .spec_for(&invocation)
                .map_err(|error| HostRunnableError::Failed {
                    detail: error.to_string(),
                })?;
        self.jobs
            .submit(spec)
            .await
            .map_err(|error| HostRunnableError::Failed {
                detail: error.to_string(),
            })?;
        Ok(HostRunnableOutcome::completed())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobTerminalEvidenceKind {
    Succeeded,
    Failed,
    Cancelled,
    WorkerLost,
    NeedsAttention,
}

impl JobTerminalEvidenceKind {
    fn from_terminal(result: &JobTerminalResult) -> Self {
        match result {
            JobTerminalResult::Succeeded { .. } => Self::Succeeded,
            JobTerminalResult::Failed { .. } => Self::Failed,
            JobTerminalResult::Cancelled => Self::Cancelled,
            JobTerminalResult::WorkerLost => Self::WorkerLost,
            JobTerminalResult::NeedsAttention { .. } => Self::NeedsAttention,
        }
    }

    fn evidence_kind(self) -> &'static str {
        match self {
            Self::Succeeded => "meerkat.detached_job.terminal.succeeded",
            Self::Failed => "meerkat.detached_job.terminal.failed",
            Self::Cancelled => "meerkat.detached_job.terminal.cancelled",
            Self::WorkerLost => "meerkat.detached_job.terminal.worker_lost",
            Self::NeedsAttention => "meerkat.detached_job.terminal.needs_attention",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobWorkGraphLink {
    job: JobReference,
    work_item: WorkItemRef,
}

impl JobWorkGraphLink {
    pub fn new(job: JobReference, work_item: WorkItemRef) -> Result<Self, JobCompositionError> {
        if job.realm_id() != work_item.realm_id {
            return Err(JobCompositionError::InvalidInput(
                "job and WorkGraph item must belong to the same realm".into(),
            ));
        }
        Ok(Self { job, work_item })
    }

    pub fn job(&self) -> &JobReference {
        &self.job
    }

    pub fn work_item(&self) -> &WorkItemRef {
        &self.work_item
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobTerminalEvidenceProjection {
    WorkGraphDisabled,
    Added(JobTerminalEvidenceKind),
    AlreadyPresent(JobTerminalEvidenceKind),
}

#[derive(Clone)]
pub struct JobTerminalEvidenceProjector {
    jobs: DetachedJobService,
    workgraph: Option<WorkGraphService>,
}

impl std::fmt::Debug for JobTerminalEvidenceProjector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobTerminalEvidenceProjector")
            .field("enabled", &self.workgraph.is_some())
            .finish()
    }
}

impl JobTerminalEvidenceProjector {
    pub fn new(jobs: DetachedJobService, workgraph: WorkGraphService) -> Self {
        Self {
            jobs,
            workgraph: Some(workgraph),
        }
    }

    pub fn disabled(jobs: DetachedJobService) -> Self {
        Self {
            jobs,
            workgraph: None,
        }
    }

    pub async fn project_terminal(
        &self,
        link: &JobWorkGraphLink,
        terminal: &JobTerminalResult,
    ) -> Result<JobTerminalEvidenceProjection, JobCompositionError> {
        let job = self.jobs.get_for_reference(&link.job).await?;
        if job.terminal_result.as_ref() != Some(terminal) {
            return Err(JobCompositionError::Corrupt(format!(
                "terminal evidence for {} disagrees with job authority",
                link.job.job_id()
            )));
        }
        let Some(workgraph) = &self.workgraph else {
            return Ok(JobTerminalEvidenceProjection::WorkGraphDisabled);
        };
        let evidence_kind = JobTerminalEvidenceKind::from_terminal(terminal);
        let evidence = WorkEvidenceRef::new(
            evidence_kind.evidence_kind(),
            format!("detached_job:{}:terminal", link.job.job_id()),
        )
        .with_label(format!("Detached job {}", link.job.job_id()))
        .with_summary(
            serde_json::to_string(terminal)
                .map_err(|error| JobCompositionError::Encode(error.to_string()))?,
        );

        loop {
            let item = workgraph
                .get(
                    Some(link.work_item.realm_id.clone()),
                    Some(link.work_item.namespace.clone()),
                    link.work_item.item_id.clone(),
                )
                .await?;
            if let Some(existing) = item
                .evidence_refs
                .iter()
                .find(|existing| existing.id == evidence.id)
            {
                if existing == &evidence {
                    return Ok(JobTerminalEvidenceProjection::AlreadyPresent(evidence_kind));
                }
                return Err(JobCompositionError::Corrupt(format!(
                    "WorkGraph evidence {} conflicts with terminal job evidence",
                    evidence.id
                )));
            }
            let request = AddEvidenceRequest {
                id: item.id,
                realm_id: Some(item.realm_id),
                namespace: Some(item.namespace),
                expected_revision: item.revision,
                evidence: evidence.clone(),
            };
            match workgraph.add_evidence(request).await {
                Ok(_) => return Ok(JobTerminalEvidenceProjection::Added(evidence_kind)),
                Err(WorkGraphError::StaleRevision { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobAwaitReceipt {
    pub reference: JobReference,
    pub operation_id: OperationId,
    pub already_terminal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobAwaitActivity {
    pub since_ms: u64,
    pub job_ids: Vec<meerkat_jobs::JobId>,
}

/// What [`JobAwaitCoordinator::reconcile_waits`] found for the running waits
/// of one session.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct JobWaitReconciliation {
    /// The jobs that had ended: the wait on each now holds its job's end.
    pub ended: Vec<meerkat_jobs::JobId>,
    /// The jobs that have not ended: the wait on each runs on.
    pub running: Vec<meerkat_jobs::JobId>,
    /// The waits the pass could not decide. Each is left running, and the
    /// next pass asks its job again.
    pub undecided: Vec<JobWaitLeftRunning>,
}

/// A running wait [`JobAwaitCoordinator::reconcile_waits`] could not decide,
/// and why. The wait is left running.
#[derive(Debug)]
#[non_exhaustive]
pub struct JobWaitLeftRunning {
    /// The wait.
    pub operation_id: OperationId,
    /// Why the pass could not decide it: the job's record could not be read
    /// ([`JobCompositionError::Job`]), the wait does not name a job as a
    /// wait of its session does ([`JobCompositionError::Corrupt`]), or the
    /// job's end could not be told to the wait.
    pub error: JobCompositionError,
}

impl JobWaitReconciliation {
    /// One warning for each wait the pass left undecided, for a caller that
    /// has nobody to hand this answer to. `asked_at` names the caller.
    pub(crate) fn warn_of_undecided(&self, session_id: &SessionId, asked_at: &'static str) {
        for left in &self.undecided {
            tracing::warn!(
                session_id = %session_id,
                operation_id = %left.operation_id,
                error = %left.error,
                asked_at,
                "a running wait on a detached job could not be decided and is left running; the \
                 session's next build or await asks its job again"
            );
        }
    }
}

#[derive(Clone)]
pub struct JobAwaitCoordinator {
    realm_id: Arc<str>,
    jobs: DetachedJobService,
    operations: Arc<dyn OpsLifecycleRegistry>,
}

impl std::fmt::Debug for JobAwaitCoordinator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobAwaitCoordinator")
            .field("realm_id", &self.realm_id)
            .finish_non_exhaustive()
    }
}

impl JobAwaitCoordinator {
    pub fn new(
        realm_id: impl Into<String>,
        jobs: DetachedJobService,
        operations: Arc<dyn OpsLifecycleRegistry>,
    ) -> Self {
        Self {
            realm_id: Arc::from(realm_id.into()),
            jobs,
            operations,
        }
    }

    /// Record that `session_id` waits for the job `reference` names, in this
    /// coordinator's registry, and answer once the registry holds the wait.
    ///
    /// A job that has already ended ends the wait at once. The call also
    /// asks every other running wait of the session for its job, as
    /// [`Self::reconcile_waits`] does: a wait whose job ended while nothing
    /// could tell the session holds that end afterwards. A wait that pass
    /// cannot decide is left running with a warning, and never fails the
    /// await.
    pub async fn await_job(
        &self,
        session_id: &SessionId,
        reference: &JobReference,
    ) -> Result<JobAwaitReceipt, JobCompositionError> {
        if reference.realm_id() != self.realm_id.as_ref() {
            return Err(DetachedJobError::NotFound(reference.job_id().clone()).into());
        }
        self.jobs
            .get_authorized_for_session(reference, session_id)
            .await?;
        let operation_id = OperationId::for_detached_job_wait(
            session_id,
            reference.realm_id(),
            reference.job_id().as_str(),
        );
        self.ensure_wait_binding(session_id, reference, &operation_id)?;
        // Close the registration race: terminal delivery may have committed
        // and even been applied after the first authorization read but before
        // MeerkatMachine accepted the wait binding. Reloading does not mutate
        // job authority; it lets the newly durable binding resolve from the
        // latest committed terminal truth.
        let latest = self
            .jobs
            .get_authorized_for_session(reference, session_id)
            .await?;
        if let Some(terminal) = &latest.terminal_result {
            self.apply_terminal_to_operation(&operation_id, terminal)?;
        }
        // The wait bound above was just asked. Every other running wait of
        // the session is asked now: the registry may have recovered one
        // whose job ended while the session had no registration, and no
        // delivery tells that end a second time.
        self.ask_running_waits(session_id, Some(&operation_id), "await_job")
            .await;
        Ok(JobAwaitReceipt {
            reference: reference.clone(),
            operation_id,
            already_terminal: latest.terminal_result.is_some(),
        })
    }

    /// Ask every running wait `session_id` holds on a detached job, in this
    /// coordinator's registry, for its job.
    ///
    /// A job's end is told to the wait by the job's delivery, once. A
    /// delivery applied while the session has no registration is told to no
    /// registry, and the session's stored operations row keeps the wait as
    /// running: the registration the session has next recovers a wait that
    /// no delivery will end. This pass reads the job of each running wait
    /// and decides it:
    ///
    /// - the job has ended: the wait is told the end exactly as a delivery
    ///   tells it, and holds it afterwards;
    /// - the job has not ended: the wait runs on;
    /// - the pass cannot tell (the job's record cannot be read, or the end
    ///   cannot be told): the wait is left running and listed in
    ///   [`JobWaitReconciliation::undecided`] with the typed cause. Nothing
    ///   is remembered about it, so the next pass asks its job again.
    ///
    /// Each wait is asked under the realm its own source names, whatever
    /// this coordinator's realm: a wait is its session's own, the read is
    /// authorized for that session in the wait's realm, and a build does not
    /// know under which realm a host awaited (a mob member is built under
    /// its mob's realm).
    ///
    /// Every session-owned build through
    /// [`FactoryAgentBuilder`](crate::FactoryAgentBuilder) with a job store
    /// and a realm makes this pass over the registry of the registration it
    /// builds on, and [`Self::await_job`] makes it over its own. A host that
    /// builds session agents with a builder of its own calls it when it
    /// builds an agent on a registration.
    ///
    /// # Errors
    /// The registry could not list its operations. No wait was asked.
    pub async fn reconcile_waits(
        &self,
        session_id: &SessionId,
    ) -> Result<JobWaitReconciliation, JobCompositionError> {
        self.reconcile_waits_except(session_id, None).await
    }

    /// [`Self::reconcile_waits`] without the wait `asked`, which its caller
    /// asked itself.
    async fn reconcile_waits_except(
        &self,
        session_id: &SessionId,
        asked: Option<&OperationId>,
    ) -> Result<JobWaitReconciliation, JobCompositionError> {
        let mut found = JobWaitReconciliation::default();
        for wait in self.operations.list_operations()? {
            if wait.kind != OperationKind::DetachedJobWait
                || wait.status != OperationStatus::Running
                || &wait.owner_session_id != session_id
                || asked == Some(&wait.id)
            {
                continue;
            }
            match self.ask_the_job_of(session_id, &wait).await {
                Ok((job_id, true)) => found.ended.push(job_id),
                Ok((job_id, false)) => found.running.push(job_id),
                Err(error) => found.undecided.push(JobWaitLeftRunning {
                    operation_id: wait.id,
                    error,
                }),
            }
        }
        Ok(found)
    }

    /// Read the job the running wait `wait` of `session_id` names. Answers
    /// the job and whether it had ended; a job that had ended has been told
    /// to the wait.
    async fn ask_the_job_of(
        &self,
        session_id: &SessionId,
        wait: &meerkat_core::ops_lifecycle::OperationLifecycleSnapshot,
    ) -> Result<(meerkat_jobs::JobId, bool), JobCompositionError> {
        let Some(OperationSource::DetachedJob { realm_id, job_id }) = &wait.operation_source else {
            return Err(JobCompositionError::Corrupt(format!(
                "running detached job wait {} has no typed job source",
                wait.id
            )));
        };
        let job_id = meerkat_jobs::JobId::new(job_id.clone())?;
        let reference = JobReference::new(realm_id.clone(), job_id.clone())?;
        // A wait is bound under the identity its session, realm and job
        // give. One held under another identity was not bound by an await.
        if wait.id
            != OperationId::for_detached_job_wait(session_id, reference.realm_id(), job_id.as_str())
        {
            return Err(JobCompositionError::Corrupt(format!(
                "operation {} conflicts with detached job wait identity",
                wait.id
            )));
        }
        let job = self
            .jobs
            .get_authorized_for_session(&reference, session_id)
            .await?;
        let Some(terminal) = &job.terminal_result else {
            return Ok((job_id, false));
        };
        self.apply_terminal_to_operation(&wait.id, terminal)?;
        Ok((job_id, true))
    }

    /// [`Self::reconcile_waits`] for a caller that has nobody to hand the
    /// answer to: every wait the pass leaves undecided, and a registry that
    /// cannot list its operations, is a warning. `asked` is a wait the
    /// caller asked itself; `asked_at` names the caller in the warnings.
    pub(crate) async fn ask_running_waits(
        &self,
        session_id: &SessionId,
        asked: Option<&OperationId>,
        asked_at: &'static str,
    ) {
        match self.reconcile_waits_except(session_id, asked).await {
            Ok(found) => found.warn_of_undecided(session_id, asked_at),
            Err(error) => tracing::warn!(
                session_id = %session_id,
                error = %error,
                asked_at,
                "the running waits of the session on detached jobs could not be listed; none \
                 was asked, and the session's next build or await asks again"
            ),
        }
    }

    /// Tell the end of a job to the wait the session has on it in this
    /// coordinator's registry.
    ///
    /// `Ok` says one of two things: the wait holds the job's end (now, or
    /// already), or the session's registration has no wait on the job, so
    /// the delivery has nothing to tell here. Neither is said by a registry
    /// that is no longer its session's. Such a registry refuses the end, and
    /// what it holds or does not hold says nothing about a wait the session
    /// has now: the answer is [`JobCompositionError::RegistryNotLive`], and
    /// the caller tells the end to the registry of the session's
    /// registration now ([`JobAwaitDeliverySink::with_registration_now`]
    /// does).
    pub async fn apply_terminal(
        &self,
        session_id: &SessionId,
        reference: &JobReference,
        terminal: &JobTerminalResult,
    ) -> Result<(), JobCompositionError> {
        if reference.realm_id() != self.realm_id.as_ref() {
            return Err(DetachedJobError::NotFound(reference.job_id().clone()).into());
        }
        let operation_id = OperationId::for_detached_job_wait(
            session_id,
            reference.realm_id(),
            reference.job_id().as_str(),
        );
        let expected_source =
            OperationSource::detached_job(reference.realm_id(), reference.job_id().as_str());
        let Some(operation) = self.operations.snapshot(&operation_id)? else {
            // Terminal delivery and notification subscription are independent
            // from explicit awaiting. Ordinary subscribed delivery must not
            // require the target session to own the job. That is the answer
            // of the session's own registry. One whose registration was
            // unregistered, discarded or removed holds no wait the session
            // registered since, and is not asked.
            return match self.operations.owner_admission() {
                Ok(OpsOwnerAdmission::Open) => Ok(()),
                Ok(admission @ (OpsOwnerAdmission::Sealed | OpsOwnerAdmission::Retired)) => {
                    Err(JobCompositionError::RegistryNotLive { admission })
                }
                // A registry that keeps no owner admission has none to lose:
                // it answers as it always did.
                Err(OpsLifecycleError::Unsupported(_)) => Ok(()),
                Err(error) => Err(error.into()),
            };
        };
        validate_wait_operation(&operation, session_id, &expected_source)?;
        let job = self
            .jobs
            .get_authorized_for_session(reference, session_id)
            .await?;
        if job.terminal_result.as_ref() != Some(terminal) {
            return Err(JobCompositionError::Corrupt(format!(
                "terminal delivery for {} disagrees with job authority",
                reference.job_id()
            )));
        }
        self.apply_terminal_to_operation(&operation_id, terminal)?;
        Ok(())
    }

    pub fn activity_for_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<JobAwaitActivity>, JobCompositionError> {
        let mut since_ms = u64::MAX;
        let mut job_ids = Vec::new();
        for operation in self.operations.list_operations()? {
            if operation.kind != OperationKind::DetachedJobWait
                || operation.status != OperationStatus::Running
                || &operation.owner_session_id != session_id
            {
                continue;
            }
            let Some(OperationSource::DetachedJob { realm_id, job_id }) =
                operation.operation_source
            else {
                return Err(JobCompositionError::Corrupt(format!(
                    "running detached job wait {} has no typed job source",
                    operation.id
                )));
            };
            if realm_id != self.realm_id.as_ref() {
                return Err(JobCompositionError::Corrupt(format!(
                    "running detached job wait {} belongs to a different realm",
                    operation.id
                )));
            }
            job_ids.push(meerkat_jobs::JobId::new(job_id)?);
            since_ms = since_ms.min(operation.started_at_ms.unwrap_or(operation.created_at_ms));
        }
        if job_ids.is_empty() {
            return Ok(None);
        }
        job_ids.sort();
        job_ids.dedup();
        Ok(Some(JobAwaitActivity { since_ms, job_ids }))
    }

    fn ensure_wait_binding(
        &self,
        session_id: &SessionId,
        reference: &JobReference,
        operation_id: &OperationId,
    ) -> Result<(), JobCompositionError> {
        let expected_source =
            OperationSource::detached_job(reference.realm_id(), reference.job_id().as_str());
        if let Some(existing) = self.operations.snapshot(operation_id)? {
            validate_wait_operation(&existing, session_id, &expected_source)?;
            if existing.status == OperationStatus::Provisioning {
                self.operations.provisioning_succeeded(operation_id)?;
            }
            return Ok(());
        }
        let spec = OperationSpec {
            id: operation_id.clone(),
            kind: OperationKind::DetachedJobWait,
            owner_session_id: session_id.clone(),
            display_name: format!("await detached job {}", reference.job_id()),
            source_label: "await_job".into(),
            operation_source: Some(expected_source.clone()),
            child_session_id: None,
            expect_peer_channel: false,
        };
        match self.operations.register_operation(spec) {
            Ok(()) => self.operations.provisioning_succeeded(operation_id)?,
            Err(OpsLifecycleError::AlreadyRegistered(_)) => {
                let existing = self.operations.snapshot(operation_id)?.ok_or_else(|| {
                    JobCompositionError::Corrupt(format!(
                        "operation {operation_id} reported duplicate registration but is absent"
                    ))
                })?;
                validate_wait_operation(&existing, session_id, &expected_source)?;
                if existing.status == OperationStatus::Provisioning {
                    self.operations.provisioning_succeeded(operation_id)?;
                }
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    fn apply_terminal_to_operation(
        &self,
        operation_id: &OperationId,
        terminal: &JobTerminalResult,
    ) -> Result<(), JobCompositionError> {
        let current = self.operations.snapshot(operation_id)?.ok_or_else(|| {
            JobCompositionError::Corrupt(format!(
                "detached job wait operation {operation_id} disappeared"
            ))
        })?;
        let encoded = serde_json::to_string(terminal)
            .map_err(|error| JobCompositionError::Encode(error.to_string()))?;
        if current.terminal {
            if wait_outcome_accepts_job_terminal(
                current.terminal_outcome.as_ref(),
                terminal,
                &encoded,
            ) {
                return Ok(());
            }
            return Err(JobCompositionError::Corrupt(format!(
                "wait operation {operation_id} terminal outcome conflicts with job authority"
            )));
        }
        let result = match terminal {
            JobTerminalResult::Succeeded { .. } => self.operations.complete_operation(
                operation_id,
                OperationResult {
                    id: operation_id.clone(),
                    content: encoded.clone(),
                    is_error: false,
                    duration_ms: 0,
                    tokens_used: 0,
                },
            ),
            JobTerminalResult::Cancelled => self
                .operations
                .cancel_operation(operation_id, Some(encoded.clone())),
            JobTerminalResult::Failed { .. }
            | JobTerminalResult::WorkerLost
            | JobTerminalResult::NeedsAttention { .. } => self
                .operations
                .fail_operation(operation_id, encoded.clone()),
        };
        if let Err(error) = result {
            // Two delivery workers can observe Running before either commits
            // the terminal operation transition. The generated registry
            // serializes them; the loser accepts the committed terminal truth
            // when it is the same job projection — or a runtime lifecycle
            // closure (e.g. the owner session unregistered mid-delivery).
            let latest = self.operations.snapshot(operation_id)?.ok_or_else(|| {
                JobCompositionError::Corrupt(format!(
                    "detached job wait operation {operation_id} disappeared"
                ))
            })?;
            if latest.terminal
                && wait_outcome_accepts_job_terminal(
                    latest.terminal_outcome.as_ref(),
                    terminal,
                    &encoded,
                )
            {
                return Ok(());
            }
            // The registry refused the end because its registration left the
            // session, and it holds the wait as that registration left it.
            // Nothing was told: the end belongs to the registry of the
            // session's registration now.
            if error == OpsLifecycleError::OwnerRetired
                && let Ok(admission @ (OpsOwnerAdmission::Sealed | OpsOwnerAdmission::Retired)) =
                    self.operations.owner_admission()
            {
                return Err(JobCompositionError::RegistryNotLive { admission });
            }
            return Err(error.into());
        }
        Ok(())
    }

    /// This coordinator over another operations registry of the same realm
    /// and job service.
    fn over(&self, operations: Arc<dyn OpsLifecycleRegistry>) -> Self {
        Self {
            realm_id: Arc::clone(&self.realm_id),
            jobs: self.jobs.clone(),
            operations,
        }
    }
}

fn validate_wait_operation(
    operation: &meerkat_core::ops_lifecycle::OperationLifecycleSnapshot,
    session_id: &SessionId,
    source: &OperationSource,
) -> Result<(), JobCompositionError> {
    if operation.kind != OperationKind::DetachedJobWait
        || &operation.owner_session_id != session_id
        || operation.operation_source.as_ref() != Some(source)
    {
        return Err(JobCompositionError::Corrupt(format!(
            "operation {} conflicts with detached job wait identity",
            operation.id
        )));
    }
    Ok(())
}

/// Whether an already-terminal wait operation's recorded outcome is
/// compatible with delivered job terminal truth, i.e. the delivery may be
/// acknowledged without re-transitioning the operation.
///
/// The outcome match is exhaustive on purpose: a new
/// [`OperationTerminalOutcome`] variant must be classified here before this
/// compiles. An unclassified variant must never fall into an implicit
/// "corrupt" bucket — that error re-fires on every delivery retry and
/// head-of-line blocks the durable delivery queue forever.
///
/// Per-variant semantics:
/// - `Completed` / `Failed` are only ever written on a `DetachedJobWait` as
///   projections of job authority, so they must agree with the delivered
///   terminal exactly (variant class and encoded payload). Disagreement is
///   split-brain job truth and stays a conflict.
/// - `Cancelled` is compatible with any delivered terminal: either it is the
///   job-truth projection of a cancelled job (reason carries the encoded
///   terminal), or the wait binding itself was cancelled independently of
///   the job — a closed wait cannot conflict with job truth it never
///   recorded.
/// - `Terminated` (owner session unregistered), `Aborted` (provisioning
///   aborted), and `Retired` are runtime lifecycle closures that never claim
///   knowledge of the job outcome. The wait binding is legitimately gone;
///   the delivery is moot for the operation and still flows to the
///   downstream sink.
fn wait_outcome_accepts_job_terminal(
    outcome: Option<&OperationTerminalOutcome>,
    terminal: &JobTerminalResult,
    encoded: &str,
) -> bool {
    let Some(outcome) = outcome else {
        // A terminal wait with no recorded outcome has lost its truth.
        return false;
    };
    match outcome {
        OperationTerminalOutcome::Completed(result) => {
            matches!(terminal, JobTerminalResult::Succeeded { .. })
                && !result.is_error
                && result.content == encoded
        }
        OperationTerminalOutcome::Failed { error } => {
            matches!(
                terminal,
                JobTerminalResult::Failed { .. }
                    | JobTerminalResult::WorkerLost
                    | JobTerminalResult::NeedsAttention { .. }
            ) && error == encoded
        }
        OperationTerminalOutcome::Cancelled { .. }
        | OperationTerminalOutcome::Terminated { .. }
        | OperationTerminalOutcome::Aborted { .. }
        | OperationTerminalOutcome::Retired => true,
    }
}

/// Answers the operations registry of the registration a session has now.
///
/// A delivery is routed with the registry of the session's registration at
/// that moment. When that registration has left the session by the time the
/// delivery is applied, the registry it was routed with is no longer the
/// session's, and [`JobAwaitDeliverySink`] asks this source for the one that
/// is.
#[async_trait]
pub trait SessionOperationsSource: Send + Sync {
    /// The registry of the session's registration at this moment, or `None`
    /// while the session has no registration.
    async fn operations_now(&self, session_id: &SessionId)
    -> Option<Arc<dyn OpsLifecycleRegistry>>;
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl SessionOperationsSource for meerkat_runtime::MeerkatMachine {
    async fn operations_now(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn OpsLifecycleRegistry>> {
        let registry: Arc<dyn OpsLifecycleRegistry> =
            self.ops_lifecycle_registry(session_id).await?;
        Some(registry)
    }
}

/// The most times one delivery asks for the registry of the session's
/// registration now.
///
/// A registration that ends between an ask and the end being told is short
/// lived by design: a predecessor settlement publishes a registration of its
/// own and removes it when its drain ends, a retried settlement publishes
/// another, and only then is the session's lasting registration published.
/// Three asks pass two such registrations and reach the lasting one. A
/// delivery that still meets a registry that is not live is not
/// acknowledged: it stays pending, and its owner applies it again at its
/// next pass over it, through a route built then.
const REGISTRATION_ASKS: usize = 3;

/// Tells a job's end to the wait its recipient session has on the job, then
/// hands the delivery to `downstream`.
///
/// Nothing is acknowledged that was not told to the session's own registry:
/// a registry that is no longer its session's
/// ([`JobCompositionError::RegistryNotLive`]) is answered with
/// [`JobDeliveryApplyError::Infrastructure`], which leaves the delivery
/// pending, unless the sink can ask for the registry of the session's
/// registration now ([`Self::with_registration_now`]) and tells the end
/// there.
#[derive(Clone)]
pub struct JobAwaitDeliverySink {
    coordinator: JobAwaitCoordinator,
    registration_now: Option<Arc<dyn SessionOperationsSource>>,
    downstream: Arc<dyn JobDeliverySink>,
}

impl JobAwaitDeliverySink {
    /// A sink over the one registry `coordinator` was built on. A delivery
    /// that meets that registry after its registration left the session
    /// stays pending.
    pub fn new(coordinator: JobAwaitCoordinator, downstream: Arc<dyn JobDeliverySink>) -> Self {
        Self {
            coordinator,
            registration_now: None,
            downstream,
        }
    }

    /// As [`Self::new`], for a host that can answer the registry of the
    /// session's registration now.
    ///
    /// A delivery that meets the routed registry after its registration left
    /// the session asks `registration_now` and tells the job's end to the
    /// registry it answers, at most three times (the reason for the number
    /// is at `REGISTRATION_ASKS`).
    ///
    /// When the session shows no other registry (it has no registration
    /// now, or the one that refused is still what it shows), the answer
    /// follows from how the routed registration left:
    ///
    /// - It was unregistered. Its registry holds no running wait, because
    ///   the unregister ended each one: there is no wait to tell there, and
    ///   the delivery goes on to `downstream`.
    /// - It was sealed (discarded, or removed without an unregister). The
    ///   stored operations row is the authority, and the registration the
    ///   session has next recovers the wait from it. This application is not
    ///   acknowledged, which leaves the delivery pending with its owner. The
    ///   owner keeps no sink: at its next pass over the delivery it applies
    ///   it through a route built then. A registration the session has by
    ///   then is told the job's end through that route. For a session that
    ///   still has none, the route is whatever its host builds for a session
    ///   without a registration, and that route's answer stands: nothing
    ///   here keeps the delivery pending longer than that one pass.
    ///
    /// Pending therefore does not mean "until the session registers". The
    /// delivery owner has no timer for a delivery it left pending, and a
    /// registration alone starts no pass. It takes the delivery up again
    /// when an executor attachment is committed as serving, or the runtime
    /// signals that a run may have ended (after each iteration and each
    /// exit of a runtime loop), for any session of the runtime; when its
    /// continuation sources or the continuations it owes change; at a
    /// reconcile; and when another delivery is committed for the same
    /// session's runtime. In a process where other sessions run, that is
    /// within one loop iteration of any of them.
    pub fn with_registration_now(
        coordinator: JobAwaitCoordinator,
        registration_now: Arc<dyn SessionOperationsSource>,
        downstream: Arc<dyn JobDeliverySink>,
    ) -> Self {
        Self {
            coordinator,
            registration_now: Some(registration_now),
            downstream,
        }
    }

    /// Tell `terminal` to the wait `session_id` has on the job, in the
    /// registry of the session's registration.
    async fn tell_the_wait(
        &self,
        session_id: &SessionId,
        reference: &JobReference,
        terminal: &JobTerminalResult,
    ) -> Result<(), JobDeliveryApplyError> {
        let mut told = self
            .coordinator
            .apply_terminal(session_id, reference, terminal)
            .await;
        let mut refused_by = Arc::clone(&self.coordinator.operations);
        let mut asks = 0;
        loop {
            let admission = match told {
                Ok(()) => return Ok(()),
                Err(JobCompositionError::RegistryNotLive { admission }) => admission,
                Err(error) => return Err(JobDeliveryApplyError::Infrastructure(error.to_string())),
            };
            let pending = |why: &str| {
                JobDeliveryApplyError::Infrastructure(format!(
                    "the end of job {} was not told to session {session_id}: its operations \
                     registry is no longer live ({admission:?}) and {why}; the delivery stays \
                     pending",
                    reference.job_id()
                ))
            };
            let Some(registration_now) = self.registration_now.as_ref() else {
                return Err(pending(
                    "this sink cannot ask for the registry of the session's registration now",
                ));
            };
            if asks == REGISTRATION_ASKS {
                return Err(pending(
                    "the session's registration changed under every ask for its registry",
                ));
            }
            asks += 1;
            let other = registration_now
                .operations_now(session_id)
                .await
                .filter(|operations| !Arc::ptr_eq(operations, &refused_by));
            let Some(operations) = other else {
                // The session shows no other registry: it has no
                // registration now, or the one that refused is still what it
                // shows (an unregister or a discard in flight), and asking
                // again now is answered the same.
                return match admission {
                    OpsOwnerAdmission::Retired => Ok(()),
                    OpsOwnerAdmission::Sealed | OpsOwnerAdmission::Open => Err(pending(
                        "the session shows no other registration to tell it to",
                    )),
                };
            };
            told = self
                .coordinator
                .over(Arc::clone(&operations))
                .apply_terminal(session_id, reference, terminal)
                .await;
            refused_by = operations;
        }
    }
}

#[async_trait]
impl JobDeliverySink for JobAwaitDeliverySink {
    async fn apply(
        &self,
        application: JobDeliveryApplication,
    ) -> Result<(), JobDeliveryApplyError> {
        let (job_id, session_id, terminal) = delivery_terminal(&application);
        if let Some(terminal) = terminal {
            let reference =
                JobReference::new(self.coordinator.realm_id.to_string(), job_id.clone())
                    .map_err(|error| JobDeliveryApplyError::Infrastructure(error.to_string()))?;
            self.tell_the_wait(session_id, &reference, terminal).await?;
        }
        self.downstream.apply(application).await
    }
}

fn delivery_terminal(
    application: &JobDeliveryApplication,
) -> (&meerkat_jobs::JobId, &SessionId, Option<&JobTerminalResult>) {
    match application {
        JobDeliveryApplication::Record {
            job_id,
            subscription,
            content,
            ..
        }
        | JobDeliveryApplication::Notification {
            job_id,
            subscription,
            content,
            ..
        }
        | JobDeliveryApplication::Event {
            job_id,
            subscription,
            content,
            ..
        } => (
            job_id,
            subscription.session_id(),
            match content {
                JobDeliveryContent::Terminal(terminal) => Some(terminal),
                JobDeliveryContent::Notification(_) => None,
            },
        ),
    }
}

fn validate_scope_component(label: &str, value: &str) -> Result<(), JobCompositionError> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(JobCompositionError::InvalidInput(format!(
            "{label} must be non-empty, canonical, and contain no control characters"
        )));
    }
    Ok(())
}
