//! The resumed run of a durable session, on its live registration.
//!
//! A durable session that stopped inside a run keeps that run open. The
//! registration that opens the session again marks the run resumable on the
//! live authority, and the runtime loop resumes it ahead of any queued work.
//! This module holds the registration's resumed-run admission, the one host
//! hook asked before such a run is resumed.

use std::sync::Arc;

use super::{MeerkatMachine, RuntimeSessionRegistrationWitness};
use crate::resumed_run_admission::ResumedRunAdmission;
use crate::traits::RuntimeDriverError;

impl MeerkatMachine {
    /// The self-fence of this machine's store, when its writes hold a host
    /// store fence ([`crate::store::RuntimeStore::self_fence`]): a run that
    /// a store fence gap suspended resumes only once its window is open.
    pub(crate) fn store_self_fence(&self) -> Option<Arc<dyn meerkat_core::host_store::SelfFence>> {
        self.store.as_ref().and_then(|store| store.self_fence())
    }

    /// Whether this machine's store refuses every later call that needs
    /// `session_id`'s runtime until its realm is reopened
    /// ([`crate::store::RuntimeStore::refuses_runtime_until_reopen`]): the
    /// store keeps that runtime's inputs as it last committed them.
    pub(crate) fn store_refuses_session_until_reopen(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> bool {
        self.store.as_ref().is_some_and(|store| {
            store.refuses_runtime_until_reopen(&crate::identifiers::LogicalRuntimeId::for_session(
                session_id,
            ))
        })
    }

    /// Whether `session_id`'s store holds a provisional tail of `run_id`:
    /// the run made a round commit, so it resumes from the cursor the tail
    /// carries. A run with none (a store fence gap suspended it before its
    /// first round commit) starts again from its bound inputs instead. A
    /// tail that cannot be read counts as held: the resume then reads it
    /// again, through the session layer, and fails as a resume does.
    pub(crate) async fn run_holds_provisional_tail(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> bool {
        let Some(store) = self.store.as_ref() else {
            return false;
        };
        let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(session_id);
        match store.session_persistence_profile() {
            crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1 => {
                match store
                    .load_head_canonical_provisional_tail(&runtime_id)
                    .await
                {
                    Ok(tail) => tail.is_some_and(|authority| authority.run_id() == run_id),
                    Err(_) => true,
                }
            }
            crate::store::RuntimeSessionPersistenceProfile::WholeBlobV1 => {
                match store.load_whole_blob_provisional_tail(&runtime_id).await {
                    Ok(tail) => tail.is_some_and(|tail| tail.authority().run_id() == run_id),
                    Err(_) => true,
                }
            }
        }
    }

    /// The run `session_id`'s durable tail left open, as its registration
    /// observes it before input recovery.
    ///
    /// Persistent input recovery marks the observed run resumable on the
    /// registration's live authority and keeps its bound inputs bound
    /// instead of requeueing them. A store failure is retried as a
    /// registration backoff. Evidence the observation cannot prove is not a
    /// resumable run: its inputs normalize as before, and the later
    /// durable-tail recovery cannot continue a run whose inputs went back to
    /// the queue.
    pub(super) async fn observe_resumable_run_for_registration(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<Option<crate::recovery::ResumableRunObservation>, RuntimeDriverError> {
        let Some(store) = self.store.as_ref() else {
            return Ok(None);
        };
        match crate::recovery::observe_resumable_run(store.as_ref(), session_id).await {
            Ok(observation) => Ok(observation),
            Err(crate::recovery::DurableTailRecoveryError::Store(error)) => {
                Err(RuntimeDriverError::RecoveryBackoff {
                    reason: format!(
                        "failed to observe the open run of session {session_id} during registration: {error}"
                    ),
                })
            }
            Err(error) => {
                tracing::warn!(
                    %session_id,
                    %error,
                    "the session's open run is not observable as resumable; its inputs normalize as before"
                );
                Ok(None)
            }
        }
    }

    /// The interrupted tool calls of `run_id`, the run `session_id`'s
    /// registration resumes, as the session's process-custody evidence
    /// records them.
    ///
    /// The attachment that serves the registration leaves a run with a
    /// provisional tail out of its settlement: the run keeps its inputs and
    /// resumes. The resumed round reads the evidence here to avoid repeating
    /// a call whose process may have run. This does not settle the evidence:
    /// a call's result cannot account for a job, monitor or hook it started.
    /// The runtime settles the evidence after the run commits.
    ///
    /// The evidence is the one the attachment installed on the session's
    /// bindings when it settled the session's earlier-incarnation processes.
    /// The read tells it the run resumes
    /// ([`InterruptedToolEvidence::run_resumes`](meerkat_core::tool_process::InterruptedToolEvidence::run_resumes)),
    /// so it also settles what the run's execution left in this host process
    /// when that execution ended here (a stop, or a teardown of an earlier
    /// registration of the session): a process that ran is interrupted
    /// evidence too, and a started call is never run again. Only the run this
    /// registration resumes is settled: the session's current run, which
    /// `ResumeRun` made current from the resumable mark. Another run id
    /// settles nothing and fails the call.
    ///
    /// Empty when the host keeps no process custody. An evidence store that
    /// cannot be read or settled, a host that keeps custody but whose
    /// evidence the attachment did not install, or a run that is not the
    /// session's current run fails the call, so the round is not dispatched
    /// without it.
    pub async fn resumed_run_interrupted_tool_calls(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<Vec<meerkat_core::tool_process::InterruptedToolCall>, RuntimeDriverError> {
        // A new dispatch always consults custody. Even under the same run
        // id the prior execution may have started additional processes.
        let Some(evidence) = self.bound_interrupted_tool_evidence(session_id).await else {
            if self.interrupted_tool_evidence_source().is_some() {
                return Err(RuntimeDriverError::Internal(format!(
                    "the tool-process custody evidence of session {session_id} is not installed, so the interrupted tool calls of run {run_id}, which resumes, cannot be read"
                )));
            }
            return Ok(Vec::new());
        };
        if self.current_run(session_id).await.as_ref() != Some(run_id) {
            return Err(RuntimeDriverError::Internal(format!(
                "run {run_id} is not the current run of session {session_id}, so it does not resume here: its tool-process custody evidence is not settled"
            )));
        }
        let calls = evidence.run_resumes(run_id).await.map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "failed to read the interrupted tool calls of run {run_id} of session {session_id}, which resumes: {error}"
            ))
        })?;
        Ok(calls
            .into_iter()
            .filter(|call| &call.run_id == run_id)
            .collect())
    }

    /// A response containing an image can launch tools without a first
    /// checkpoint. Once the machine makes this run current again, read its
    /// custody once and lend the result to this registration for one apply.
    /// A detached job can have been admitted without a process. The dispatch
    /// itself proves an input restart even when the snapshot is empty.
    pub(crate) async fn bind_input_resume_evidence(
        &self,
        session_id: &meerkat_core::SessionId,
        run_id: &meerkat_core::RunId,
    ) -> Result<Arc<super::InputResumeDispatch>, RuntimeDriverError> {
        let calls = self
            .resumed_run_interrupted_tool_calls(session_id, run_id)
            .await?;
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "session {session_id} lost its registration while resuming run {run_id}"
            ))
        })?;
        // A host without custody has no evidence read that checks the
        // current run. A stale bind must never replace its live dispatch.
        let authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if super::dsl_authority::current_run_id_from_authority(&authority).as_ref() != Some(run_id)
        {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: format!("cannot restart inactive run {run_id} of session {session_id}"),
            });
        }
        let dispatch = Arc::new(super::InputResumeDispatch {
            id: super::InputResumeDispatchId(uuid::Uuid::new_v4()),
            evidence: super::InputResumeEvidence(calls.into()),
        });
        entry
            .interrupted_tool_notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .input_resume = Some((run_id.clone(), Arc::downgrade(&dispatch)));
        Ok(dispatch)
    }

    /// Read this run's dispatch once. An ordinary run sees no evidence.
    /// A delayed apply whose dispatch expired or whose run is no longer
    /// current cannot start a fresh turn, even after another restart has
    /// replaced the registration's view.
    pub async fn input_resume_evidence(
        &self,
        session_id: &meerkat_core::SessionId,
        run_id: &meerkat_core::RunId,
    ) -> Result<Option<super::InputResumeEvidence>, RuntimeDriverError> {
        let expected = super::InputResumeDispatch::expected();
        let stale = || RuntimeDriverError::StaleAuthority {
            reason: format!(
                "input restart of run {run_id} is no longer current for session {session_id}"
            ),
        };
        let sessions = self.sessions.read().await;
        let Some(entry) = sessions.get(session_id) else {
            // A direct host apply can precede the machine registration.
            return if expected.is_some() {
                Err(stale())
            } else {
                Ok(None)
            };
        };
        let slot = entry
            .interrupted_tool_notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .input_resume
            .clone();
        let authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = super::dsl_authority::current_run_id_from_authority(&authority);
        let Some((_, dispatch)) = slot.filter(|(bound, _)| bound == run_id) else {
            // A fresh direct apply need not have begun a machine run. A
            // child of a resume cannot use that path after replacement.
            if expected.is_some() || current.as_ref().is_some_and(|id| id != run_id) {
                return Err(stale());
            }
            return Ok(None);
        };
        let dispatch = dispatch.upgrade().ok_or_else(stale)?;
        if current.as_ref() != Some(run_id) || expected.is_some_and(|id| id != dispatch.id) {
            return Err(stale());
        }
        Ok(Some(dispatch.evidence.clone()))
    }

    /// A live channel can open after the first dispatch of a suspended run.
    /// Consult the same dispatch facts as the loop before forwarding any
    /// text or interrupt. The registration lends its existing read here,
    /// leaving custody and the native session's apply untouched.
    pub async fn runtime_apply_route(
        &self,
        session_id: &meerkat_core::SessionId,
        run_id: &meerkat_core::RunId,
        primitive: &meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Result<super::RuntimeApplyRoute, RuntimeDriverError> {
        // A second interruption can leave a cursor for a run that previously
        // resumed from inputs. Its expired input dispatch no longer applies.
        if super::RuntimeApplyRoute::for_dispatch(primitive, false)
            == super::RuntimeApplyRoute::NativeResume
        {
            return Ok(super::RuntimeApplyRoute::NativeResume);
        }
        let resume = self.input_resume_evidence(session_id, run_id).await?;
        Ok(super::RuntimeApplyRoute::for_dispatch(
            primitive,
            resume.is_some(),
        ))
    }

    /// The run ended under the runtime's terminal guard. An earlier attach
    /// left this run's evidence to its resume. Keep the read owed even if
    /// the run was stopped or refused before the executor could resume it.
    pub(crate) async fn owe_ended_run_evidence(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) {
        let sessions = self.sessions.read().await;
        let Some(entry) = sessions.get(session_id) else {
            return;
        };
        let Some(evidence) = entry
            .canonical_runtime_bindings
            .as_ref()
            .and_then(|bindings| bindings.interrupted_tool_evidence().get())
        else {
            return;
        };
        let mut pending = entry
            .interrupted_tool_notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.owe_read(super::EndedRunEvidenceRead {
            run_id: run_id.clone(),
            evidence,
        });
        // A failed apply may park even when it ended a resumed run.
        if let Some(wake) = entry.wake_sender() {
            let _ = wake.try_send(());
        }
    }

    /// Read the durable records without settling processes a second time.
    /// A failed or cancelled read leaves the same obligation at the front.
    pub(crate) async fn prepare_ended_run_notices(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<(), meerkat_core::tool_process::InterruptedToolEvidenceError> {
        let pending = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(());
            };
            Arc::clone(&entry.interrupted_tool_notices)
        };
        loop {
            let next = pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .reads
                .front()
                .cloned();
            let Some(super::EndedRunEvidenceRead { run_id, evidence }) = next else {
                return Ok(());
            };
            let calls = evidence.interrupted_calls().await?;
            let mut owed = Vec::new();
            let mut moot = Vec::new();
            super::InterruptedToolNotices::collect_completed_run(
                calls.iter().filter(|call| call.run_id == run_id),
                &mut owed,
                &mut moot,
            );
            if !moot.is_empty()
                && let Err(error) = evidence.acknowledge(&moot).await
            {
                tracing::warn!(
                    %session_id, %run_id, %error,
                    "completed process markers remain for the next materialization"
                );
            }
            let mut slot = pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.enqueue(super::InterruptedToolNotices {
                evidence,
                calls: owed,
            });
            let _ = slot.reads.pop_front();
        }
    }

    /// The run `session_id`'s current registration keeps resumable, if any.
    pub async fn resumable_run_id(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Option<meerkat_core::lifecycle::RunId> {
        let driver = {
            let sessions = self.sessions.read().await;
            Arc::clone(&sessions.get(session_id)?.driver)
        };
        driver.lock().await.resumable_run_id()
    }

    /// The inputs of the stored run cursor that `session_id`'s current
    /// registration discarded at its input recovery while it marked the
    /// cursor's run resumable: an ephemeral input ends with its host, and
    /// its stored row is deleted. The recovery drive and the same-process
    /// resume read them to continue the run on the inputs the registration
    /// kept. Empty for a session this machine has not registered. Live only:
    /// never stored, and a later registration holds none.
    pub(crate) async fn recovery_discarded_cursor_inputs(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> std::collections::HashSet<meerkat_core::lifecycle::InputId> {
        let driver = {
            let sessions = self.sessions.read().await;
            match sessions.get(session_id) {
                Some(entry) => Arc::clone(&entry.driver),
                None => return std::collections::HashSet::new(),
            }
        };
        driver.lock().await.recovery_discarded_cursor_inputs()
    }

    /// The run `session_id`'s current registration keeps resumable while its
    /// resumed-run admission could not decide, if any: the run stays marked,
    /// with its inputs bound and none ended, until a later lap of the
    /// runtime loop or a later registration asks the admission again and it
    /// answers.
    pub async fn resumed_run_admission_held(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Option<meerkat_core::lifecycle::RunId> {
        let driver = {
            let sessions = self.sessions.read().await;
            Arc::clone(&sessions.get(session_id)?.driver)
        };
        driver.lock().await.resumed_run_admission_held()
    }

    /// The run `session_id`'s current registration marked resumable and has
    /// neither resumed nor settled, with where it stands with its admission;
    /// `None` when the registration marks no run, or the session has no
    /// registration in this process.
    ///
    /// A host polls this to see a run that waits. It is answered from the
    /// session's state in memory, from the moment the registration marks
    /// the run: whether or not an executor is attached, and whether or not
    /// the session's runtime loop makes passes. The read asks nothing of the
    /// admission, makes no store call, applies no machine input and wakes
    /// nothing, so it never moves
    /// [`ResumedRunAdmissionUndecided::rounds`](crate::ResumedRunAdmissionUndecided::rounds).
    /// It does not wait out a busy session either: the read gives up its
    /// wait for the session's own state after
    /// [`PENDING_RESUMED_RUN_READ_BOUND`](crate::PENDING_RESUMED_RUN_READ_BOUND)
    /// (a store commit in flight holds that state), and then, as for a
    /// session whose registration needs a reload, answers
    /// [`PendingResumedRunRead::NotReadableNow`](crate::PendingResumedRunRead::NotReadableNow).
    /// That constant is the length of that one wait, not a bound on the
    /// call. The lookup of the session in the machine's session map comes
    /// first and is outside it: that lookup returns promptly because no
    /// holder of the map waits on a store or on a session while it holds
    /// the map, not because the read bounds it.
    ///
    /// The machine decides the answer: the run it marks, whether it holds
    /// that run for its admission
    /// ([`ResumedRunAdmissionState::Held`](crate::ResumedRunAdmissionState::Held),
    /// otherwise
    /// [`ResumedRunAdmissionState::MarkedNotHeld`](crate::ResumedRunAdmissionState::MarkedNotHeld)),
    /// and whether its stop was asked
    /// ([`PendingResumedRun::stop_requested`](crate::PendingResumedRun::stop_requested)).
    /// The rounds, their cause and their reason are what this registration
    /// noted of the held run: diagnostics, absent when it noted none.
    ///
    /// The answer is `None` once the run resumes or its settlement commits
    /// (its admission answered, or it was stopped, settled as retained,
    /// reset or destroyed). A stop that is recorded and not yet settled is
    /// still answered, with `stop_requested`. `None` alone does not say
    /// which: read the terminal receipt of the run's input
    /// ([`Self::input_terminal_receipt`]). A new registration starts over:
    /// its rounds and its times begin again.
    pub async fn pending_resumed_run(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Option<crate::resumed_run_admission::PendingResumedRunRead> {
        let (driver, reload_required) = {
            let sessions = self.sessions.read().await;
            let entry = sessions.get(session_id)?;
            (
                Arc::clone(&entry.driver),
                entry.require_durability_ready().is_err(),
            )
        };
        Self::read_pending_resumed_run(session_id, &driver, reload_required).await
    }

    /// [`Self::pending_resumed_run`] for every session registered in this
    /// process: one answer for each session that marks a run or cannot be
    /// read now, in session id order. The sessions are read one after
    /// another; for each session that cannot be read, the read first waits
    /// out
    /// [`PENDING_RESUMED_RUN_READ_BOUND`](crate::PENDING_RESUMED_RUN_READ_BOUND).
    /// The call as a whole has no bound of its own.
    pub async fn pending_resumed_runs(
        &self,
    ) -> Vec<crate::resumed_run_admission::PendingResumedRunRead> {
        let mut registered: Vec<_> = {
            let sessions = self.sessions.read().await;
            sessions
                .iter()
                .map(|(session_id, entry)| {
                    (
                        session_id.clone(),
                        Arc::clone(&entry.driver),
                        entry.require_durability_ready().is_err(),
                    )
                })
                .collect()
        };
        registered.sort_by_key(|(session_id, _, _)| session_id.to_string());
        let mut reads = Vec::new();
        for (session_id, driver, reload_required) in &registered {
            if let Some(read) =
                Self::read_pending_resumed_run(session_id, driver, *reload_required).await
            {
                reads.push(read);
            }
        }
        reads
    }

    /// One session's marked run. The session's state is waited for at most
    /// the read bound, and a registration that needs a reload is not read:
    /// its in-memory state is not what the next registration will hold.
    async fn read_pending_resumed_run(
        session_id: &meerkat_core::types::SessionId,
        driver: &super::SharedDriver,
        reload_required: bool,
    ) -> Option<crate::resumed_run_admission::PendingResumedRunRead> {
        use crate::resumed_run_admission::{PENDING_RESUMED_RUN_READ_BOUND, PendingResumedRunRead};

        let not_readable = || {
            Some(PendingResumedRunRead::NotReadableNow {
                session_id: session_id.clone(),
            })
        };
        if reload_required {
            return not_readable();
        }
        let Ok(driver) =
            crate::tokio::time::timeout(PENDING_RESUMED_RUN_READ_BOUND, driver.lock()).await
        else {
            return not_readable();
        };
        driver
            .pending_resumed_run(session_id)
            .map(PendingResumedRunRead::Pending)
    }

    /// Settle the run `session_id`'s registration retained, without resuming
    /// it and without a model request: the run a restart left open (a crash,
    /// a power cut, or a graceful stop that kept the run), which the
    /// registration marked resumable and which has not begun again.
    ///
    /// The machine decides (`SettleRetainedRun`), under the session's
    /// mutation gate. With no run current and a run marked, it records that
    /// run's stop, as [`Self::stop_run`] records the stop of a run marked
    /// resumable: the run never resumes, and the runtime loop settles it at
    /// its next lap, before it asks any run-start hold or resumed-run
    /// admission. Every input bound to the run ends `Abandoned { Cancelled }`,
    /// the run's provisional tail is closed as an interrupted run (every
    /// committed round kept, open calls answered as outcome-unknown, the
    /// interrupted notice appended), and the run's terminal is published on
    /// the session's stream. A host that holds the session's run starts
    /// ([`super::RunStartHoldReason::HostRecovery`]) is settled all the same:
    /// its hold only keeps the run from resuming before the settle. Queued
    /// inputs and the holds are untouched.
    ///
    /// The call answers
    /// [`RetainedRunSettlement::Settled`](crate::RetainedRunSettlement::Settled)
    /// only from committed facts, read under the session's mutation gate once
    /// the settlement ended (the runtime loop holds the gate through the
    /// settlement's commit and its tail repair, and requires the reload of a
    /// tail the repair left standing before it releases the gate): the
    /// registration is ready, neither drains for its unregister nor owes one,
    /// no longer marks the run, and every input bound to the run holds its
    /// committed terminal, `Abandoned { Cancelled }` when this settle or a
    /// stop ended the run, `Abandoned { Reset }` or `Abandoned { Retired }`
    /// when a reset or a retire ended it first. The call never answers
    /// `Settled` when:
    ///
    /// - the settlement's write failed, so the registration needs a
    ///   durability reload, which loses the stop: the reload refusal
    ///   ([`RuntimeDriverError::RecoveryRepairBlocked`]), and the reloaded
    ///   registration keeps the run again;
    /// - the settlement committed but its tail repair left the run's
    ///   provisional tail standing, so the registration needs a durability
    ///   reload: the reload refusal too. The run's inputs keep their
    ///   committed terminals, so the reloaded registration keeps no run, and
    ///   the tail is left to the session's durable-tail recovery;
    /// - the session's store realm lost its fence (another writer took it,
    ///   or the realm stopped itself), or an unregister ended the run first:
    ///   the refusal of a session that leaves this process
    ///   ([`RuntimeDriverError::UnregisterInProgress`] while it drains, the
    ///   unregister's own refusal while one is owed,
    ///   [`RuntimeDriverError::NotReady`] once it is gone). A realm that lost
    ///   its fence refuses this writer's every read and write until it is
    ///   opened again, so the registration cannot record its unregister and
    ///   needs a reload that no reload in this process can make: a settle
    ///   answers [`RuntimeDriverError::StaleAuthority`] every time, never
    ///   the reload refusal.
    ///   An unregister that keeps queued work (a mob Shutdown's default)
    ///   ends the run's inputs `Abandoned { Stopped }`, whatever each
    ///   input's state; one that stops ends them `Abandoned { Cancelled }`.
    ///
    /// A registration that still keeps the run once the waits end is settled
    /// again within the call: one that replaced the registration that
    /// accepted the settle (a reload) keeps the run again, and a runtime loop
    /// that met a lost store fence answers the run's waiters before it tears
    /// the session down, without settling the run.
    ///
    /// A run that is current (the marked run resumed, or another run
    /// started) is never stopped here: the answer is
    /// [`RetainedRunSettlement::Busy`](crate::RetainedRunSettlement::Busy)
    /// with that run. A registration that cannot settle the run it marked now
    /// (draining for its unregister, whose next registration finds the run
    /// open again, or initializing, retired or stopped) answers `Busy` with no
    /// run. With no run current and none marked, the answer is
    /// [`RetainedRunSettlement::NotRetained`](crate::RetainedRunSettlement::NotRetained).
    /// Neither changes anything.
    ///
    /// Idempotent per run: a settle that arrives while the run's settlement
    /// is pending joins it and gets the same answer, and a settle after it
    /// (a retry after a lost reply) finds nothing retained, `NotRetained`;
    /// the run's inputs then read `Abandoned { Cancelled }` through
    /// [`Self::input_terminal_receipt`]. The call has no deadline of its own:
    /// the settlement waits for an executor (a registration with none
    /// settles the run when one is attached) and for the session's store to
    /// take writes (a store fence gap). Dropping the call never undoes the
    /// settle: the stop the machine recorded stands.
    ///
    /// # Errors
    /// [`RuntimeDriverError::NotReady`] for a session with no registration
    /// in this process, the refusal of a registration that needs a
    /// durability reload, the refusal of one whose unregister is owed or
    /// running, and those refusals for a settlement that did not commit.
    /// [`RuntimeDriverError::StaleAuthority`] when the registration needs a
    /// durability reload while the session's store realm has lost its fence.
    /// [`RuntimeDriverError::InputTerminalNotYetReadable`] when the
    /// registration no longer keeps the run but an input bound to it reads
    /// no committed terminal.
    pub async fn settle_retained_run(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<crate::retained_run::RetainedRunSettlement, RuntimeDriverError> {
        use crate::retained_run::{RetainedRunSettledInput, RetainedRunSettlement};

        let mut gate = self.lock_retained_run_settle_gate(session_id).await?;
        loop {
            if let Some(refusal) = self
                .lifecycle_mutation_refused_by_unregister(session_id)
                .await
            {
                return Err(refusal);
            }
            // The run the registration marked, observed under the gate the
            // machine decides under.
            let observed_run_id = self.marked_resumable_run_id(session_id).await?;
            let (_, effects) = self
                .apply_session_dsl_input(
                    session_id,
                    super::dsl::MeerkatMachineInput::SettleRetainedRun {
                        run_id: observed_run_id.as_ref().map(super::dsl::RunId::from_domain),
                    },
                    "SettleRetainedRun",
                )
                .await
                .map_err(RuntimeDriverError::Internal)?;
            let (verdict, run_id) = effects
                .as_slice()
                .iter()
                .find_map(|effect| match effect {
                    super::dsl::MeerkatMachineEffect::RetainedRunSettleResolved {
                        verdict,
                        run_id,
                    } => Some((*verdict, run_id.clone())),
                    _ => None,
                })
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "SettleRetainedRun committed without RetainedRunSettleResolved".to_string(),
                    )
                })?;
            let run_id = run_id
                .map(|run_id| {
                    uuid::Uuid::parse_str(&run_id.0)
                        .map(meerkat_core::lifecycle::RunId::from_uuid)
                        .map_err(|error| {
                            RuntimeDriverError::Internal(format!(
                                "RetainedRunSettleResolved carried a malformed run id {run_id:?}: {error}"
                            ))
                        })
                })
                .transpose()?;
            let run_id = match verdict {
                super::dsl::RetainedRunSettleVerdict::NotRetained => {
                    return Ok(RetainedRunSettlement::NotRetained);
                }
                super::dsl::RetainedRunSettleVerdict::Busy => {
                    return Ok(RetainedRunSettlement::Busy {
                        current_run_id: run_id,
                    });
                }
                super::dsl::RetainedRunSettleVerdict::Accepted => run_id.ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "an accepted SettleRetainedRun named no run".to_string(),
                    )
                })?,
            };
            // Under the gate, which the loop's settlement takes too: the run
            // is still marked, so the waiters registered here are answered by
            // its settlement, or by the end of this registration.
            let (driver, completions, wake_tx) = {
                let sessions = self.sessions.read().await;
                let entry = sessions
                    .get(session_id)
                    .ok_or(RuntimeDriverError::NotReady {
                        state: crate::runtime_state::RuntimeState::Destroyed,
                    })?;
                (
                    Arc::clone(&entry.driver),
                    Arc::clone(&entry.completions),
                    entry.wake_sender(),
                )
            };
            let bound_input_ids = driver.lock().await.resumed_run_bound_input_ids(&run_id);
            let waiters = {
                let mut completions = completions.lock().await;
                bound_input_ids
                    .iter()
                    .map(|input_id| completions.register(input_id.clone()))
                    .collect::<Vec<_>>()
            };
            drop(gate);
            // The loop may be parked on a run-start hold: wake it, so it
            // settles the stopped run at its next lap.
            if let Some(wake_tx) = wake_tx {
                let _ = wake_tx.try_send(());
            }
            for waiter in waiters {
                // Ended by the settlement, or by the end of the registration
                // (a reload, a teardown): what committed is read below.
                let _ = waiter.try_wait_with_terminal_outcome().await;
            }
            #[cfg(any(test, feature = "test-support"))]
            self.run_retained_run_settle_before_gate_test_hook(session_id)
                .await;
            // The facts, under the gate the loop holds through the
            // settlement's commit and its tail repair. A registration that
            // needs a reload, or is gone, refuses here.
            gate = self.lock_retained_run_settle_gate(session_id).await?;
            if let Some(refusal) = self
                .lifecycle_mutation_refused_by_unregister(session_id)
                .await
            {
                return Err(refusal);
            }
            if self.registration_drains(session_id).await? {
                // The session leaves this process through its unregister,
                // which ends the run's inputs or keeps them for the next
                // registration: nothing was settled here.
                return Err(RuntimeDriverError::UnregisterInProgress {
                    runtime_id: crate::identifiers::LogicalRuntimeId::for_session(session_id),
                });
            }
            if self.marked_resumable_run_id(session_id).await?.as_ref() == Some(&run_id) {
                // The registration still keeps the run: one that replaced
                // the registration that accepted the settle (a reload) keeps
                // it again, or the loop answered the waiters without settling
                // it (a lost store fence, before its teardown). Settle it
                // again, under the registration as it is now.
                continue;
            }
            let mut inputs = Vec::with_capacity(bound_input_ids.len());
            for input_id in bound_input_ids {
                let Some(terminal) = self.committed_input_terminal(session_id, &input_id).await
                else {
                    return Err(RuntimeDriverError::InputTerminalNotYetReadable {
                        reason: format!(
                            "the settlement of run {run_id} left input {input_id} with no committed \
                             terminal"
                        ),
                        input_id,
                    });
                };
                inputs.push(RetainedRunSettledInput { input_id, terminal });
            }
            return Ok(RetainedRunSettlement::Settled { run_id, inputs });
        }
    }

    /// The session's durability-ready mutation gate, for
    /// [`Self::settle_retained_run`]. A registration that needs a durability
    /// reload while the store realm has lost its fence (another writer took
    /// it, or the realm stopped itself) refuses as a session that leaves this
    /// process, [`RuntimeDriverError::StaleAuthority`]: the realm refuses
    /// this writer until it is opened again, the reload's reads included, so
    /// no reload here can serve the session.
    async fn lock_retained_run_settle_gate(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, RuntimeDriverError> {
        match self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await
        {
            Err(RuntimeDriverError::RecoveryRepairBlocked { .. })
                if self.store_self_fence().is_some_and(|fence| fence.lost()) =>
            {
                Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "the store realm of session {session_id} lost its fence and refuses \
                         this writer until it is opened again; the run it retained is not \
                         settled in this process"
                    ),
                })
            }
            gate => gate,
        }
    }

    /// The run `session_id`'s registration marks resumable, read from its
    /// machine authority. Read under the session's mutation gate.
    async fn marked_resumable_run_id(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<Option<meerkat_core::lifecycle::RunId>, RuntimeDriverError> {
        let sessions = self.sessions.read().await;
        let entry = sessions
            .get(session_id)
            .ok_or(RuntimeDriverError::NotReady {
                state: crate::runtime_state::RuntimeState::Destroyed,
            })?;
        let authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(super::dsl_authority::resumable_run_id_from_authority(
            &authority,
        ))
    }

    /// Whether `session_id`'s registration drains for its unregister, read
    /// from its machine authority. Read under the session's mutation gate.
    async fn registration_drains(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<bool, RuntimeDriverError> {
        let sessions = self.sessions.read().await;
        let entry = sessions
            .get(session_id)
            .ok_or(RuntimeDriverError::NotReady {
                state: crate::runtime_state::RuntimeState::Destroyed,
            })?;
        let authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(authority.state().registration_phase
            == crate::meerkat_machine::dsl::RegistrationPhase::Draining)
    }

    /// Whether the provisional tail `store` holds for `run_id` of
    /// `session_id` holds committed work of that run: work the store keeps,
    /// which may have carried a call out or put the run's inputs into the
    /// committed body, and which a replay of the run's inputs would ask for
    /// again, or append again, without it.
    ///
    /// The one answer to that question. The session layer asks it before it
    /// discards the tail of a failed run whose inputs would be replayed, the
    /// runtime loop asks it before it hands such a failure over as
    /// replayable, and the release of a run marked resumable
    /// ([`Self::release_resumable_run`]) asks it before it discards the
    /// run's tail: a run whose tail holds committed work is never replayed.
    /// A release of such a run is refused. Its failure is settled in the
    /// process, as a failed resumed run's is: its inputs end with it, in the
    /// commit of its terminal, and its tail is closed as an interrupted run
    /// with every row kept.
    ///
    /// On a WholeBlob store the answer is read from the tail's document
    /// (`Self::whole_blob_tail_holds_committed_work`): a call of the run,
    /// written or staged, or a cursor that records the run's re-base. On a
    /// HeadCanonical store it is whether the run's provisional checkpoint is
    /// applied to the physical head, which the store never discards
    /// (`Self::head_canonical_checkpoint_holds_committed_work`). Two
    /// readings fail closed: a document that does not decode counts, and a
    /// store that cannot say counts as applied. The tail of another run and
    /// no tail at all hold none.
    pub async fn run_tail_holds_committed_work(
        store: &dyn crate::store::RuntimeStore,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<bool, crate::store::RuntimeStoreError> {
        let runtime_id = crate::identifiers::LogicalRuntimeId::for_session(session_id);
        match store.session_persistence_profile() {
            crate::store::RuntimeSessionPersistenceProfile::WholeBlobV1 => Ok(store
                .load_whole_blob_provisional_tail(&runtime_id)
                .await?
                .filter(|tail| tail.authority().run_id() == run_id)
                .is_some_and(|tail| {
                    Self::whole_blob_tail_holds_committed_work(run_id, tail.candidate_bytes())
                })),
            crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1 => {
                let Some(provisional) = store
                    .load_head_canonical_provisional_tail(&runtime_id)
                    .await?
                    .filter(|provisional| provisional.run_id() == run_id)
                else {
                    return Ok(false);
                };
                // What the store says of this checkpoint: its recovery
                // source, when it names the checkpoint just read. A source
                // that names another, and no source, say nothing of it.
                let store_says_applied = store
                    .load_durable_tail_recovery_source(&runtime_id)
                    .await?
                    .filter(|source| source.provisional_authority() == Some(&provisional))
                    .map(|source| source.provisional_target_applied());
                Ok(Self::head_canonical_checkpoint_holds_committed_work(
                    store_says_applied,
                ))
            }
        }
    }

    /// Whether `candidate`, the document of `run_id`'s WholeBlob provisional
    /// tail, holds committed work of the run.
    ///
    /// It does when the document holds an assistant message of the run that
    /// asks for a tool call (the round's second commit, or a later save,
    /// wrote it); when its run cursor names the run and stages such a
    /// message (the round's first commit, which lands before the call is
    /// dispatched); and when its run cursor names the run and records that
    /// the run re-based, so that the run's inputs are in the committed body
    /// since the re-base. The tail of a run that asked for no tool and never
    /// re-based holds none.
    ///
    /// A document that does not decode counts: nothing proves that no call
    /// of the run ran, or that its inputs are not committed. So do a cursor
    /// that does not decode and a cursor that names another run.
    pub(crate) fn whole_blob_tail_holds_committed_work(
        run_id: &meerkat_core::lifecycle::RunId,
        candidate: &[u8],
    ) -> bool {
        let Ok(document) = meerkat_core::Session::decode_whole_blob_document(candidate) else {
            return true;
        };
        let session = document.session();
        match session.try_run_cursor() {
            Err(_) => return true,
            Ok(Some(cursor)) => {
                if cursor.run_id != *run_id
                    || cursor.rebased
                    || cursor.resume_point.staged_message().is_some()
                {
                    return true;
                }
            }
            Ok(None) => {}
        }
        session.messages().iter().any(|message| {
            matches!(
                message,
                meerkat_core::Message::BlockAssistant(assistant)
                    if assistant.identity.run_id.as_ref() == Some(run_id)
                        && assistant.blocks.iter().any(|block| {
                            matches!(block, meerkat_core::AssistantBlock::ToolUse { .. })
                        })
            )
        })
    }

    /// Whether a run's HeadCanonical provisional checkpoint holds committed
    /// work of the run, given what the store says of whether that checkpoint
    /// is applied to the physical head: `Some(true)` applied, `Some(false)`
    /// an incomplete intent, which the store discards whole, and `None` when
    /// the store has nothing to say of this checkpoint.
    ///
    /// An applied checkpoint holds it: the store never discards one. A store
    /// that cannot say counts as applied.
    pub(crate) fn head_canonical_checkpoint_holds_committed_work(
        store_says_applied: Option<bool>,
    ) -> bool {
        store_says_applied.unwrap_or(true)
    }

    /// Release the run `session_id`'s registration marked resumable to
    /// ordinary requeue: its provisional tail is discarded first, by its
    /// exact authority, and then its bound inputs go back to their lanes,
    /// committed durably, and the loop wakes to serve them. A crash in
    /// between leaves bound inputs and no tail, which registration
    /// normalizes as an interrupted run's. A tail that cannot be discarded
    /// (another run's stands, or the exact discard lost its race) releases
    /// nothing and fails. A registration that no longer marks `run_id`
    /// releases nothing.
    ///
    /// A run whose tail holds committed work of the run
    /// ([`Self::run_tail_holds_committed_work`]) is refused, and nothing is
    /// released: the run stays marked, with its tail and its inputs as they
    /// were. A call of the run that the tail holds, written or staged, may
    /// have run: a release would discard its record and begin the run's
    /// inputs again from a transcript without it. The inputs of a run whose
    /// tail records that it re-based are already in the committed body, so
    /// running them again would duplicate them. Resume such a run, or settle
    /// it ([`Self::settle_retained_run`]). A tail that cannot be read
    /// refuses the release too.
    pub async fn release_resumable_run(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<Vec<meerkat_core::lifecycle::InputId>, RuntimeDriverError> {
        let _gate = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (driver, wake_tx) = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(Vec::new());
            };
            (Arc::clone(&entry.driver), entry.wake_sender())
        };
        let requeued = {
            let mut driver = driver.lock().await;
            if driver.resumable_run_id().as_ref() != Some(run_id) {
                return Ok(Vec::new());
            }
            if driver.run_tail_records_rebase(run_id).await? {
                return Err(RuntimeDriverError::Internal(format!(
                    "run {run_id} of session {session_id} is not released: its provisional tail records its re-base, so its inputs are already committed; settle it instead"
                )));
            }
            let holds_committed_work = driver
                .run_tail_holds_committed_work(session_id, run_id)
                .await
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "run {run_id} of session {session_id} is not released: its provisional tail could not be read: {error}"
                    ))
                })?;
            if holds_committed_work {
                return Err(RuntimeDriverError::Internal(format!(
                    "run {run_id} of session {session_id} is not released: its provisional tail holds committed work of the run, so a call of the run may have run; resume the run or settle it instead"
                )));
            }
            if !driver.discard_run_provisional_tail(run_id).await? {
                return Err(RuntimeDriverError::Internal(format!(
                    "run {run_id} of session {session_id} is not released: a provisional tail it does not own stands, or its exact discard lost its race"
                )));
            }
            driver.release_resumable_run(run_id).await?
        };
        if let Some(wake_tx) = wake_tx {
            let _ = wake_tx.try_send(());
        }
        Ok(requeued)
    }

    /// Require a registration-authorized cold reload of `session_id`'s
    /// persistent runtime: its shared durability gate refuses every later
    /// ordinary mutation, so nothing the live runtime realizes from here is
    /// committed, until registration cold-loads a fresh driver from durable
    /// state. Returns whether a registered persistent session was degraded.
    ///
    /// The session layer calls it when durable state it was about to change
    /// in step with the runtime (a failed run's provisional tail) could not
    /// be changed: the runtime must then not commit its half either.
    pub async fn require_session_durability_reload(
        &self,
        session_id: &meerkat_core::types::SessionId,
        operation: &'static str,
        reason: impl Into<String>,
    ) -> bool {
        let reason = reason.into();
        let sessions = self.sessions.read().await;
        sessions
            .get(session_id)
            .and_then(|entry| entry.durability_health.as_ref())
            .is_some_and(|health| health.mark_reload_required(operation, reason))
    }

    /// Bind `admission` to the exact current registration of its session.
    ///
    /// The runtime asks it before it resumes a run the session left open (see
    /// [`ResumedRunAdmission`]). A registration holds one admission for its
    /// lifetime: binding the same admission again is accepted, another one is
    /// refused. A replaced, reopened or unregistered registration starts
    /// without one. Bind it before the session's executor is attached: the
    /// runtime asks only once the executor is attached and the loop is about
    /// to resume the run.
    pub async fn bind_resumed_run_admission(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
        admission: Arc<dyn ResumedRunAdmission>,
    ) -> Result<(), RuntimeDriverError> {
        let stale = || RuntimeDriverError::StaleAuthority {
            reason: "resumed run admission registration witness is not current".to_string(),
        };
        if !registration.belongs_to(self) {
            return Err(stale());
        }
        let _gate = self
            .lock_current_durability_ready_session_mutation_gate(registration.session_id())
            .await?;
        let sessions = self.sessions.read().await;
        let entry = sessions.get(registration.session_id()).ok_or_else(stale)?;
        if !registration.matches_entry(entry) || &entry.epoch_id != registration.epoch_id() {
            return Err(stale());
        }
        entry.resumed_run_admission.bind(admission)
    }

    /// Whether the exact current registration of its session already holds
    /// a resumed-run admission.
    ///
    /// A host that adopts a registration bound by an earlier composition (a
    /// restore in the same process) reads this instead of binding a second
    /// admission, which the registration would refuse.
    pub async fn resumed_run_admission_bound(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> Result<bool, RuntimeDriverError> {
        let stale = || RuntimeDriverError::StaleAuthority {
            reason: "resumed run admission registration witness is not current".to_string(),
        };
        if !registration.belongs_to(self) {
            return Err(stale());
        }
        let sessions = self.sessions.read().await;
        let entry = sessions.get(registration.session_id()).ok_or_else(stale)?;
        if !registration.matches_entry(entry) || &entry.epoch_id != registration.epoch_id() {
            return Err(stale());
        }
        Ok(entry.resumed_run_admission.current().is_some())
    }

    /// The resumed-run admission bound to `session_id`'s current
    /// registration, if any.
    pub(crate) async fn resumed_run_admission(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Option<Arc<dyn ResumedRunAdmission>> {
        self.sessions
            .read()
            .await
            .get(session_id)
            .and_then(|entry| entry.resumed_run_admission.current())
    }
}

impl super::driver::DriverEntry {
    fn resumed_run_shell(&self) -> &crate::driver::EphemeralRuntimeDriver {
        match self {
            super::driver::DriverEntry::Ephemeral(driver) => driver,
            super::driver::DriverEntry::Persistent(driver) => driver.inner_ref(),
        }
    }

    fn resumed_run_shell_mut(&mut self) -> &mut crate::driver::EphemeralRuntimeDriver {
        match self {
            super::driver::DriverEntry::Ephemeral(driver) => driver,
            super::driver::DriverEntry::Persistent(driver) => driver.inner_mut(),
        }
    }

    /// Mark `run_id` resumable again after a reset or destroy that ended its
    /// mark failed before its sweep finished, so the run's bound inputs stay
    /// guarded: no other run may start over the run's provisional tail. The
    /// mark lives on the live authority only, so nothing durable changes.
    /// False, logged, when the machine refuses the mark; the caller returns
    /// its own error either way.
    pub(crate) fn restore_ended_resumable_run(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> bool {
        let restored = self.resumed_run_shell_mut().mark_run_resumable(run_id);
        if !restored {
            tracing::error!(
                %run_id,
                "a failed reset or destroy could not mark the run it ended resumable again"
            );
        }
        restored
    }

    /// Whether `input_id` is still bound to the open `run_id`: staged for it,
    /// or applied by one of its committed rounds.
    pub(crate) fn input_bound_to_open_run(
        &self,
        input_id: &meerkat_core::lifecycle::InputId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> bool {
        self.resumed_run_shell()
            .input_bound_to_open_run(input_id, run_id)
    }

    /// The session this runtime's machine is registered for, if any.
    pub(crate) fn session_id(&self) -> Option<meerkat_core::types::SessionId> {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        authority
            .state()
            .session_id
            .as_ref()
            .and_then(|session_id| meerkat_core::types::SessionId::parse(&session_id.0).ok())
    }

    /// Whether the machine would suspend `run_id` for this runtime's stop now:
    /// `SuspendRunForStop` previewed on a fork of the live authority, for a
    /// graceful requeue stop on a durable session, the run current, its turn
    /// not ended and no live-boundary join outstanding. The unregister saga
    /// asks the executor to suspend only then, so the loop's own application
    /// is refused only by a change in between; a run it would not suspend is
    /// hard-cancelled as before, with its terminal on the session's stream.
    pub(crate) fn suspension_admissible(&self, run_id: &meerkat_core::lifecycle::RunId) -> bool {
        let durable_session = matches!(self, super::driver::DriverEntry::Persistent(_));
        if !durable_session || !self.stop_keeps_queued_work() {
            return false;
        }
        let authority = self.shared_dsl_authority();
        super::MeerkatMachine::preview_dsl_input_on_shared_authority(
            &authority,
            crate::meerkat_machine::dsl::MeerkatMachineInput::SuspendRunForStop {
                run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                durable_session,
                cause: crate::meerkat_machine::dsl::RunSuspensionCause::RequeueStop,
            },
            "SuspendRunForStop",
        )
        .is_ok()
    }

    /// Whether a stop was asked of the run marked resumable (the machine's
    /// stop intent names it): a cancel the run accepted before a store fence
    /// gap suspended it, a stop or an interrupt of it at the fence, or one of
    /// it while it was marked resumable (suspended by the gap, or left open
    /// by a restart). Such a run never resumes; the runtime settles it.
    pub(crate) fn resumable_run_stop_requested(&self) -> bool {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        state.resumable_run_id.is_some() && state.run_stop_requested == state.resumable_run_id
    }

    /// The run marked resumable that the machine holds because its
    /// resumed-run admission could not decide, if any.
    pub(crate) fn resumed_run_admission_held(&self) -> Option<meerkat_core::lifecycle::RunId> {
        self.shell_driver().resumed_run_admission_held()
    }

    /// Hold the run `run_id` marked resumable after one more undecided round
    /// of its admission, and note the round once the machine has accepted
    /// the hold (see
    /// [`crate::driver::ephemeral::EphemeralRuntimeDriver::hold_resumed_run_for_admission`]).
    pub(crate) fn hold_resumed_run_for_admission(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
        cause: crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause,
        reason: &str,
    ) -> Result<(), crate::RuntimeDriverError> {
        self.shell_driver_mut()
            .hold_resumed_run_for_admission(run_id, cause, reason)
    }

    /// The run this registration marked resumable and has neither resumed
    /// nor settled, as it stands now: the machine's mark, the machine's
    /// hold and the machine's stop intent, with how long the registration
    /// has marked the run and, for a run the machine holds, what the
    /// registration noted of its undecided rounds. `None` when no run is
    /// marked. Reads only: no machine input, no store call.
    pub(crate) fn pending_resumed_run(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Option<crate::resumed_run_admission::PendingResumedRun> {
        let now = meerkat_core::time_compat::Instant::now();
        let mark = self.resumable_run_id();
        let hold = self.resumed_run_admission_held();
        let driver = self.shell_driver();
        let admission = crate::resumed_run_admission::resumed_run_admission_state(
            mark.as_ref(),
            hold.as_ref(),
            driver.resumed_run_admission_note(),
            now,
        )?;
        let run_id = mark?;
        Some(crate::resumed_run_admission::PendingResumedRun {
            session_id: session_id.clone(),
            marked_for: driver.resumable_mark_elapsed(&run_id, now),
            stop_requested: self.resumable_run_stop_requested(),
            run_id,
            admission,
        })
    }

    /// Release the admission hold of the run `run_id` (see
    /// [`crate::driver::ephemeral::EphemeralRuntimeDriver::release_resumed_run_admission`]).
    pub(crate) fn release_resumed_run_admission(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<(), crate::RuntimeDriverError> {
        self.shell_driver_mut()
            .release_resumed_run_admission(run_id)
    }

    /// The session's unfinished inputs its store keeps: every active input
    /// but an ephemeral one, which no store holds (an input whose row does
    /// not say counts as kept).
    pub(crate) fn store_kept_input_ids(&self) -> Vec<meerkat_core::lifecycle::InputId> {
        let driver = self.as_driver();
        driver
            .active_input_ids()
            .into_iter()
            .filter(|input_id| {
                driver.stored_input_state(input_id).is_none_or(|stored| {
                    stored.state.durability != Some(crate::input::InputDurability::Ephemeral)
                })
            })
            .collect()
    }

    /// Whether the registration is draining for an unregister: its runtime is
    /// stopping, whatever it keeps for the next start.
    pub(crate) fn registration_draining(&self) -> bool {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        authority.state().registration_phase
            == crate::meerkat_machine::dsl::RegistrationPhase::Draining
    }

    /// Whether this runtime's stop keeps its queued work for the next start:
    /// a graceful unregister that requeues, or the rollback of a
    /// materialization that never served, which keeps every input its
    /// registration recovered (either way, the inputs bound to a run marked
    /// resumable whose stop was asked end as stopped). Such a stop leaves a
    /// run the session left open to the next registration, which finds it
    /// open again; every other stop ends that run with the stop.
    pub(crate) fn stop_keeps_queued_work(&self) -> bool {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining
            && matches!(
                state.unregister_queued_inputs,
                crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Requeue
                    | crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Keep
            )
    }

    /// Whether this runtime's stop requeues its queued work for the next
    /// start: the registration drains for an unregister that began with the
    /// requeue disposition. Narrower than [`Self::stop_keeps_queued_work`],
    /// which is also true for the rollback of a materialization that never
    /// served. Such a stop keeps an eligible queued prompt queued, so an
    /// input a failed run hands back to its lane under it is kept without
    /// its run.
    pub(crate) fn stop_requeues_queued_work(&self) -> bool {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining
            && state.unregister_queued_inputs
                == crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Requeue
    }

    /// The inputs still bound to the open `run_id`, in admission order.
    pub(crate) fn resumed_run_bound_input_ids(
        &self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Vec<meerkat_core::lifecycle::InputId> {
        self.resumed_run_shell().resumed_run_bound_input_ids(run_id)
    }

    /// Repair the provisional tail of `run_id`, a marked run settled without
    /// resuming, once its inputs' abandonment has committed: the durable-tail
    /// recovery a registration runs, guarded to that run
    /// (`crate::recovery::recover_durable_tail_for_run`), commits the tail as
    /// an interrupted run (every row kept, open calls answered as
    /// outcome-unknown, the interrupted notice appended), and the inputs stay
    /// terminal with the settlement's reason. It runs under this driver's
    /// lock, on the store's current tail, as a registration's recovery does;
    /// the store's fences hold across processes. A crash between the
    /// settlement and the repair leaves the same state for the next
    /// registration's recovery.
    ///
    /// Returns whether the session must reload before it serves again:
    /// `true` only when a tail is left standing (another run's, one the
    /// recovery held, refused or would continue, or a failed recovery), which
    /// would refuse the next run's first round commit and is the next
    /// registration's to judge.
    ///
    /// `false` when the repair committed, as after a cancelled run's settle
    /// ([`Self::settle_cancelled_run_tail`]): the repair wrote a boundary this
    /// registration did not commit, and the session layer resynchronizes the
    /// actor seeded from the tail from that committed boundary, its
    /// checkpointer's receipt and base included, at its next step under the
    /// turn boundary. Also `false` when no tail stood (the committed document
    /// was already aligned). An ephemeral runtime keeps no tail.
    pub(crate) async fn repair_settled_run_tail(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> bool {
        self.repair_run_tail(session_id, run_id, None).await
    }

    /// [`Self::repair_settled_run_tail`] for a run this registration ran and
    /// whose failure it has just committed with `ended_inputs`, the run's
    /// inputs, ended. The recovery is told those inputs
    /// (`crate::recovery::recover_durable_tail_for_ended_run`): the run's exit
    /// wrote its closing save without a run cursor, so the tail itself no
    /// longer names them, and without them the recovery could not tell an
    /// input queued beside the run from the tail's own.
    pub(crate) async fn repair_ended_run_tail(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
        ended_inputs: &[meerkat_core::lifecycle::InputId],
    ) -> bool {
        self.repair_run_tail(session_id, run_id, Some(ended_inputs))
            .await
    }

    /// Whether the provisional tail this driver's store holds for `run_id`
    /// holds committed work of the run
    /// ([`super::MeerkatMachine::run_tail_holds_committed_work`], the one
    /// answer to that question). An ephemeral runtime keeps no tail.
    pub(crate) async fn run_tail_holds_committed_work(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<bool, crate::store::RuntimeStoreError> {
        let super::driver::DriverEntry::Persistent(driver) = self else {
            return Ok(false);
        };
        super::MeerkatMachine::run_tail_holds_committed_work(driver.store_ref(), session_id, run_id)
            .await
    }

    async fn repair_run_tail(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
        ended_inputs: Option<&[meerkat_core::lifecycle::InputId]>,
    ) -> bool {
        let super::driver::DriverEntry::Persistent(driver) = self else {
            return false;
        };
        let outcome = match ended_inputs {
            Some(ended_inputs) => {
                crate::recovery::recover_durable_tail_for_ended_run(
                    driver.store_ref(),
                    session_id,
                    run_id,
                    ended_inputs,
                )
                .await
            }
            None => {
                crate::recovery::recover_durable_tail_for_run(
                    driver.store_ref(),
                    session_id,
                    run_id,
                )
                .await
            }
        };
        let left = match &outcome {
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. })) => {
                return false;
            }
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::Committed {
                boundary_sequence,
                ..
            })) => {
                tracing::info!(
                    %session_id,
                    %run_id,
                    boundary_sequence,
                    "repaired the settled run's provisional tail as an interrupted run"
                );
                return false;
            }
            Ok(None) => "another run's provisional tail stands".to_string(),
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::Held)) => {
                "the recovery held the tail".to_string()
            }
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::Refused)) => {
                "the recovery refused the tail".to_string()
            }
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::Continue { .. })) => {
                "the recovery would continue the run".to_string()
            }
            Err(error) => format!("the recovery failed: {error}"),
        };
        tracing::warn!(
            %session_id,
            %run_id,
            reason = %left,
            "the settled run's provisional tail was not repaired"
        );
        true
    }

    /// Close the provisional tail of `run_id`, a run whose cancellation the
    /// loop has just committed, as an interrupted run.
    ///
    /// A cancel (a user interrupt, a run stop, a refused suspension) drops
    /// the run future, so the run's last round commit stays in the store as
    /// its provisional tail, cursor included. Left standing, that tail
    /// refuses the session's next ordinary save and the next run's first
    /// commit until a registration's recovery settles it. Once the
    /// cancellation committed (no current run, the run's inputs abandoned),
    /// the durable-tail recovery a registration runs, guarded to that run
    /// ([`crate::recovery::recover_durable_tail_for_run`]), commits the tail
    /// as an interrupted run here instead: every row kept, open calls
    /// answered as outcome-unknown, the interrupted notice appended.
    ///
    /// This asks for no reload, as [`Self::repair_settled_run_tail`] asks
    /// none after a committed repair. The session layer kept the live actor,
    /// and its next step under the turn boundary resynchronizes that actor
    /// from the committed boundary, the checkpointer's receipt and base
    /// included. Unlike that repair, it asks none for a tail it leaves
    /// either: a tail the recovery holds, refuses or would continue, another
    /// run's tail, and a failed recovery are left as they stand, for the next
    /// registration's recovery, and logged. A suspended run never comes here: the loop realizes a
    /// suspension before its cancelled arm. An ephemeral runtime keeps no
    /// tail.
    pub(crate) async fn settle_cancelled_run_tail(
        &self,
        session_id: &meerkat_core::types::SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) {
        let super::driver::DriverEntry::Persistent(driver) = self else {
            return;
        };
        let outcome =
            crate::recovery::recover_durable_tail_for_run(driver.store_ref(), session_id, run_id)
                .await;
        let left = match &outcome {
            // No tail stood: the run left nothing to settle.
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. })) => {
                return;
            }
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::Committed {
                boundary_sequence,
                ..
            })) => {
                tracing::info!(
                    %session_id,
                    %run_id,
                    boundary_sequence,
                    "closed the cancelled run's provisional tail as an interrupted run"
                );
                return;
            }
            Ok(None) => "another run's provisional tail stands".to_string(),
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::Held)) => {
                "the recovery held the tail".to_string()
            }
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::Refused)) => {
                "the recovery refused the tail".to_string()
            }
            Ok(Some(crate::recovery::DurableTailRecoveryOutcome::Continue { .. })) => {
                "the recovery would continue the run".to_string()
            }
            Err(error) => format!("the recovery failed: {error}"),
        };
        tracing::warn!(
            %session_id,
            %run_id,
            reason = %left,
            "the cancelled run's provisional tail was not settled; it stays for the next registration's recovery"
        );
    }

    /// Clear the requeue marks a graceful stop left on a resumed run's
    /// inputs as it starts, durably for a persistent runtime, before the run
    /// is dispatched.
    pub(crate) async fn clear_resumed_run_stop_marks(
        &mut self,
        input_ids: &[meerkat_core::lifecycle::InputId],
    ) -> Result<(), RuntimeDriverError> {
        match self {
            super::driver::DriverEntry::Ephemeral(driver) => {
                driver.clear_stop_requeue_marks(input_ids);
                Ok(())
            }
            super::driver::DriverEntry::Persistent(driver) => {
                driver.clear_resumed_run_stop_marks(input_ids).await
            }
        }
    }

    /// Whether a graceful stop that kept the open `run_id` has outlived its
    /// max age at `now`, for any of the run's bound inputs.
    pub(crate) fn resumable_run_stop_requeue_expired(
        &self,
        run_id: &meerkat_core::lifecycle::RunId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        self.resumed_run_shell()
            .resumable_run_stop_requeue_expired(run_id, now)
    }

    /// The payloads of a resumed run's bound inputs, from the ledger.
    pub(crate) fn hydrate_resumed_run_inputs(
        &self,
        run_id: &meerkat_core::lifecycle::RunId,
        input_ids: &[meerkat_core::lifecycle::InputId],
    ) -> Result<Vec<(meerkat_core::lifecycle::InputId, crate::input::Input)>, RuntimeDriverError>
    {
        self.resumed_run_shell()
            .hydrate_resumed_run_inputs(run_id, input_ids)
    }
}
