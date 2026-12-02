//! A governed starter's job end through the durable continuation owner.
//!
//! On a governed runtime a background job's end cannot start a turn by
//! itself: a turn needs a work authority, and the job's end has none. What
//! the starter left behind is the retained work identity of the run that
//! started the job (the shell keeps it with the job's starter fact). The
//! runtime's feed wake hands such an end to the carrier installed here,
//! [`StarterJobEndContinuationCarrier`], which commits it exactly as a
//! fork_off or council outcome is committed: one retained completion in
//! [`STARTER_JOB_END_NAMESPACE`], owed to the starter's session, under the
//! key `shell:{job_id}`, carrying the job's durable completion record and
//! the starting run's retained work.
//!
//! The host's delivery owner drains the committed row. On a governed runtime
//! the drain confirms the job against the session's LIVE registration (the
//! runtime answers [`meerkat_runtime::MeerkatMachine::starter_job_end_for_resume`]:
//! the registration still holds the starter fact with that retained work
//! and no turn has been told the end), mints the resume request from the
//! committed row, and the runtime's native owner checks the current
//! original invocation, grant and ceilings before the turn is admitted
//! ([`meerkat_runtime::MeerkatMachine::accept_retained_resume`]). A refused
//! resume (the grant was withdrawn, the destination was superseded, the
//! registration is not the one that started the job) settles the row as
//! refused for good: no turn, and the end is reported by the ordinary
//! notice at the agent's next turn.
//!
//! Nothing is borrowed and no authority outlives its turn. A composition
//! that arms no delivery owner admits no such row: the end stays a notice.

use std::sync::{Arc, Weak};

use meerkat_core::SessionId;
use meerkat_runtime::starter_job_end::{
    StarterJobEnd, StarterJobEndCarrier, StarterJobEndDelivery,
};
use meerkat_runtime::{MeerkatMachine, RuntimeDeliveryInbox};

use crate::{
    ContinuationBody, ContinuationDelivery, ContinuationHandling, ContinuationKey,
    ContinuationOwner, ContinuationOwnerService, ContinuationProducer, ContinuationResultRef,
    RetainedJobFacts, RetainedJobLookup, RetainedJobRecord, RetainedJobSource,
    SessionAddressResolver,
};

/// The reserved host namespace of starter job ends: Core's own, never a
/// host's.
pub const STARTER_JOB_END_NAMESPACE: &str = "meerkat.shell-job-end";

/// The continuation producer of starter job ends.
pub fn starter_job_end_producer() -> ContinuationProducer {
    ContinuationProducer::Host {
        namespace: STARTER_JOB_END_NAMESPACE.to_string(),
    }
}

/// Whether `delivery` is a starter job's end.
pub(crate) fn is_starter_job_end(delivery: &ContinuationDelivery) -> bool {
    matches!(
        &delivery.result.producer,
        ContinuationProducer::Host { namespace } if namespace.as_str() == STARTER_JOB_END_NAMESPACE
    )
}

/// Whether the committed delivery `delivery`, whose row carries the retained
/// work `identity`, is exactly the end the session's live registration still
/// owes (`owed`, its answer now): the same retained work and the same
/// result, and the row's own body (the notice the turn's request will hold)
/// is that result. A registration that owes nothing, other retained work,
/// another result for the same job, or a body that is not the named result
/// is not this delivery's owner.
pub(crate) fn confirms_committed_end(
    owed: Option<&StarterJobEnd>,
    identity: &meerkat_core::retained_work::RetainedWorkIdentity,
    delivery: &ContinuationDelivery,
) -> bool {
    let body_is_the_named_result = match &delivery.body {
        ContinuationBody::Notice {
            notice_kind,
            body,
            blocks,
        } => meerkat_runtime::starter_job_end::starter_job_end_facts_digest(
            notice_kind,
            body.as_deref(),
            blocks,
        )
        .is_ok_and(|digest| digest == delivery.result.result_digest),
        _ => false,
    };
    body_is_the_named_result
        && owed.is_some_and(|end| {
            end.job_id == delivery.result.producer_id
                && &end.retained_work == identity
                && end.result_digest == delivery.result.result_digest
        })
}

/// The delivery that carries `end`: key `shell:{job_id}`, the job's result
/// digest, its durable record as the notice.
fn delivery_of(end: &StarterJobEnd) -> Result<ContinuationDelivery, String> {
    Ok(ContinuationDelivery {
        key: ContinuationKey::new(format!("shell:{}", end.job_id))
            .map_err(|error| error.to_string())?,
        result: ContinuationResultRef {
            producer: starter_job_end_producer(),
            producer_id: end.job_id.clone(),
            result_digest: end.result_digest.clone(),
            summary: None,
        },
        body: ContinuationBody::notice(end.record.clone()),
        // The record waits for the owner's next turn in the queue lane: an
        // idle starter gets one turn that sees it, and a governed runtime
        // admits no steering resume while a turn runs.
        handling: ContinuationHandling::Queue,
    })
}

/// The job the runtime handed over, as its committed owner at submission:
/// the runtime's live registration answered these facts when it handed the
/// end over. The drain asks the registration again at admission.
struct HandedOverJob<'a> {
    session_id: &'a SessionId,
    end: &'a StarterJobEnd,
}

#[async_trait::async_trait]
impl RetainedJobSource for HandedOverJob<'_> {
    async fn retained_job(
        &self,
        producer: &ContinuationProducer,
        job_id: &str,
    ) -> RetainedJobLookup {
        if *producer != starter_job_end_producer() || job_id != self.end.job_id {
            return RetainedJobLookup::Absent;
        }
        RetainedJobLookup::Found(RetainedJobFacts {
            owner_session_id: self.session_id.clone(),
            retained_work: Some(self.end.retained_work.clone()),
            result_digest: self.end.result_digest.clone(),
        })
    }
}

/// Commits a governed starter's job end as a retained completion in the
/// runtime's delivery inbox. Installed on the runtime by the runtime-backed
/// composition.
pub struct StarterJobEndContinuationCarrier {
    inbox: RuntimeDeliveryInbox,
    runtime: Weak<MeerkatMachine>,
}

impl StarterJobEndContinuationCarrier {
    pub fn new(inbox: RuntimeDeliveryInbox, runtime: &Arc<MeerkatMachine>) -> Self {
        Self {
            inbox,
            runtime: Arc::downgrade(runtime),
        }
    }
}

impl std::fmt::Debug for StarterJobEndContinuationCarrier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StarterJobEndContinuationCarrier")
            .finish_non_exhaustive()
    }
}

fn now_ms() -> u64 {
    u64::try_from(
        meerkat_core::time_compat::SystemTime::now()
            .duration_since(meerkat_core::time_compat::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

#[async_trait::async_trait]
impl StarterJobEndCarrier for StarterJobEndContinuationCarrier {
    async fn deliver(
        &self,
        session_id: &SessionId,
        end: StarterJobEnd,
    ) -> Result<StarterJobEndDelivery, String> {
        let runtime = self
            .runtime
            .upgrade()
            .ok_or_else(|| "the host runtime is gone".to_string())?;
        let continuations = ContinuationOwnerService::new(
            self.inbox.clone(),
            Arc::new(SessionAddressResolver),
            runtime,
        );
        let handed_over = HandedOverJob {
            session_id,
            end: &end,
        };
        let record = RetainedJobRecord::from_owner(
            &handed_over,
            starter_job_end_producer(),
            end.job_id.clone(),
        )
        .await?
        .ok_or_else(|| "the handed-over job names no committed outcome".to_string())?;
        let delivery = delivery_of(&end)?;
        let owner = ContinuationOwner::Session {
            session_id: session_id.clone(),
        };
        // An earlier end of this session that is committed and neither
        // admitted nor refused yet keeps this one back: the turn it starts
        // takes every end the session's feed holds, this one included, so a
        // second delivery beside it would only race that turn. Read from
        // the delivery inbox, the owner of what is pending.
        let address = meerkat_runtime::LogicalRuntimeId::for_session(session_id);
        let source = format!("host:{STARTER_JOB_END_NAMESPACE}");
        let earlier_pending = self
            .inbox
            .list_pending(&address, usize::MAX)
            .await
            .map_err(|error| error.to_string())?
            .iter()
            .any(|pending| {
                pending.submission.kind() == meerkat_runtime::RuntimeDeliveryKind::Continuation
                    && pending.submission.source_id() == source
                    && pending.submission.interaction_lineage_id() != delivery.key.as_str()
            });
        if earlier_pending {
            return Ok(StarterJobEndDelivery::EarlierPending);
        }
        // Whether the key was committed before this call: the runtime gives
        // a wake's place back when the wake committed nothing new. One wake
        // per session hands ends over, so nothing commits this key between
        // the read and the submission.
        let committed_before = !matches!(
            continuations
                .continuation_status(&owner, &delivery.key)
                .await
                .map_err(|error| error.to_string())?,
            crate::ContinuationStatus::NotCommitted
        );
        continuations
            .submit_retained_completion(&owner, delivery, &record, now_ms())
            .await
            .map_err(|error| error.to_string())?;
        Ok(if committed_before {
            StarterJobEndDelivery::AlreadyCommitted
        } else {
            StarterJobEndDelivery::Committed
        })
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;

    use meerkat_core::event::BackgroundJobTerminalStatus;
    use meerkat_core::lifecycle::RunId;
    use meerkat_core::retained_work::RetainedWorkIdentity;
    use meerkat_core::types::{SystemNoticeBlock, SystemNoticeKind, SystemNoticeMessage};
    use meerkat_runtime::starter_job_end::{StarterJobEnd, starter_job_end_result_digest};

    use super::{confirms_committed_end, delivery_of, is_starter_job_end};

    fn work(run_id: &RunId) -> RetainedWorkIdentity {
        RetainedWorkIdentity::new(
            "rt:session:starter",
            run_id.clone(),
            Vec::new(),
            BTreeMap::new(),
            None,
        )
    }

    /// The end of `job_id` with result text `detail`, as the runtime builds
    /// it for the starting run `run_id`: a fresh record value each time.
    fn end(job_id: &str, detail: &str, run_id: &RunId) -> StarterJobEnd {
        let record = SystemNoticeMessage::with_blocks(
            SystemNoticeKind::BackgroundJob,
            Some(format!("Background job {job_id} finished (completed):")),
            vec![SystemNoticeBlock::BackgroundJob {
                job_id: job_id.to_string(),
                display_name: Some("shell background job".to_string()),
                status: BackgroundJobTerminalStatus::Completed,
                detail: Some(detail.to_string()),
                persisted: true,
            }],
        );
        let result_digest = starter_job_end_result_digest(&record).expect("digest");
        StarterJobEnd {
            job_id: job_id.to_string(),
            record,
            retained_work: work(run_id),
            result_digest,
        }
    }

    /// The delivery owner confirms a committed job end against what the
    /// live registration answers when it is asked, which is a record built
    /// later than the one the wake handed over. The same result is
    /// confirmed; a different result for the same job, other retained work,
    /// another job and a registration that owes nothing are not.
    #[test]
    fn the_confirmation_takes_a_later_build_of_the_same_result_and_refuses_a_different_one() {
        let run_id = RunId::new();
        let handed_over = end("job-1", "exit code 0\nresult", &run_id);
        let delivery = delivery_of(&handed_over).expect("delivery");
        assert!(is_starter_job_end(&delivery));
        let identity = work(&run_id);

        // The registration's answer at the drain: the same result, in a
        // record value built at another time.
        let mut later = end("job-1", "exit code 0\nresult", &run_id);
        later.record.created_at = meerkat_core::types::MessageTimestamp::UNIX_EPOCH;
        assert_ne!(
            later.record, handed_over.record,
            "two builds, two record values"
        );
        assert!(confirms_committed_end(Some(&later), &identity, &delivery));

        // A genuinely different result for the same job id.
        let other_result = end("job-1", "exit code 0\nanother result", &run_id);
        assert!(!confirms_committed_end(
            Some(&other_result),
            &identity,
            &delivery
        ));
        // The same result owed to another run's work.
        let other_work = end("job-1", "exit code 0\nresult", &RunId::new());
        assert!(!confirms_committed_end(
            Some(&other_work),
            &identity,
            &delivery
        ));
        // Another job with the same result text.
        let other_job = end("job-2", "exit code 0\nresult", &run_id);
        assert!(!confirms_committed_end(
            Some(&other_job),
            &identity,
            &delivery
        ));
        // Nothing owed: a restart, a withdrawn fact, an end already told.
        assert!(!confirms_committed_end(None, &identity, &delivery));
        // A row whose body is not the result it names: the notice the turn
        // would hold is another job's text under this job's digest.
        let mut other_body = delivery;
        other_body.body = delivery_of(&other_result).expect("delivery").body;
        assert!(!confirms_committed_end(
            Some(&later),
            &identity,
            &other_body
        ));
    }
}
