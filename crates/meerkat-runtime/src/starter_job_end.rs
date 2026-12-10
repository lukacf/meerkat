//! The end of a background job the session's own agent started, as a governed
//! runtime hands it to the retained-work carrier.
//!
//! On an ungoverned runtime the feed wake admits the job-end continuation
//! itself. A governed runtime admits work only under a work authority, and a
//! job's end has none of its own: what its starter left behind is the
//! retained work identity of the run that started the job, which proves
//! identity only. The turn is therefore asked as a resume of exactly that
//! work: the wake hands the end to the [`StarterJobEndCarrier`] its host
//! installed, which commits it as a delivery the runtime's retained-resume
//! admission is asked from
//! ([`crate::meerkat_machine::MeerkatMachine::accept_retained_resume`]). The
//! native owner then checks the current original invocation, grant and
//! ceilings. Nothing is borrowed and no authority outlives its turn.

use meerkat_core::retained_work::RetainedWorkIdentity;
use meerkat_core::types::{SessionId, SystemNoticeBlock, SystemNoticeKind, SystemNoticeMessage};
use sha2::{Digest, Sha256};

/// One ended starter job as the carrier delivers it.
#[derive(Debug, Clone, PartialEq)]
pub struct StarterJobEnd {
    /// The job's id, as the start answered it to the agent.
    pub job_id: String,
    /// The job's durable completion record: the notice a job-end turn's
    /// first request holds.
    pub record: SystemNoticeMessage,
    /// The retained work of the run that started the job. Identity only.
    pub retained_work: RetainedWorkIdentity,
    /// Digest of `record`, the committed result the delivery names
    /// ([`starter_job_end_result_digest`]).
    pub result_digest: String,
}

/// Delivers the end of a starter job whose starting run holds retained work.
///
/// Installed once by the host composition
/// ([`crate::meerkat_machine::MeerkatMachine::install_starter_job_end_carrier`]).
/// Without one a governed starter's job end starts no turn: it is reported
/// by the ordinary notice at the agent's next turn.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait StarterJobEndCarrier: Send + Sync {
    /// Commit `end` as a delivery owed to `session_id`, idempotently by the
    /// job, and say whether this call committed it or an earlier one had.
    /// An error leaves the end with the runtime, which asks again.
    async fn deliver(
        &self,
        session_id: &SessionId,
        end: StarterJobEnd,
    ) -> Result<StarterJobEndDelivery, String>;
}

/// What a carrier did with one ended starter job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StarterJobEndDelivery {
    /// This call committed the delivery: one governed turn will be asked.
    Committed,
    /// An earlier call had committed it; nothing new was committed.
    AlreadyCommitted,
    /// An earlier end of this session is committed and neither admitted
    /// nor refused yet: nothing was committed. The runtime asks again, and
    /// this end is handed over once that delivery is settled, unless the
    /// turn it starts has told this end by then.
    EarlierPending,
}

/// The digest a delivery of `record` names as its committed result: the
/// lowercase hex SHA-256 of the JSON of the record's result facts, which are
/// its kind, its body and its blocks (the job's id, name, terminal status and
/// result text). The record's `created_at` is no part of it: a record value
/// is built whenever it is asked for, by the wake that hands the end over and
/// again by the registration that confirms the committed delivery, and both
/// must name the same result.
pub fn starter_job_end_result_digest(record: &SystemNoticeMessage) -> Result<String, String> {
    starter_job_end_facts_digest(&record.kind, record.body.as_deref(), &record.blocks)
}

/// [`starter_job_end_result_digest`] over the result facts themselves, as a
/// committed delivery's body holds them (kind, body, blocks and no time).
pub fn starter_job_end_facts_digest(
    kind: &SystemNoticeKind,
    body: Option<&str>,
    blocks: &[SystemNoticeBlock],
) -> Result<String, String> {
    let bytes = serde_json::to_vec(&(kind, body, blocks)).map_err(|error| error.to_string())?;
    let digest = Sha256::digest(&bytes);
    let mut rendered = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        // Writing to a String is infallible; the formatter error is
        // discarded deliberately rather than unwrapped.
        let _ = write!(rendered, "{byte:02x}");
    }
    Ok(rendered)
}

/// Why a starter job end carrier could not be installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StarterJobEndCarrierInstallRefused {
    /// A carrier is already installed on this runtime.
    #[error("a starter job end carrier is already installed")]
    AlreadyInstalled,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::starter_job_end_result_digest;
    use meerkat_core::event::BackgroundJobTerminalStatus;
    use meerkat_core::types::{
        MessageTimestamp, SystemNoticeBlock, SystemNoticeKind, SystemNoticeMessage,
    };

    fn record(
        job_id: &str,
        status: BackgroundJobTerminalStatus,
        detail: &str,
    ) -> SystemNoticeMessage {
        SystemNoticeMessage::with_blocks(
            SystemNoticeKind::BackgroundJob,
            Some(format!(
                "Background job {job_id} finished ({}):",
                status.as_str()
            )),
            vec![SystemNoticeBlock::BackgroundJob {
                job_id: job_id.to_string(),
                display_name: Some("shell background job".to_string()),
                status,
                detail: Some(detail.to_string()),
                persisted: true,
            }],
        )
    }

    /// Two builds of one job's record, at different times, name one result.
    #[test]
    fn a_starter_job_ends_digest_is_the_same_for_two_builds_of_its_record() {
        let first = record(
            "job-1",
            BackgroundJobTerminalStatus::Completed,
            "exit code 0\nout",
        );
        let mut second = record(
            "job-1",
            BackgroundJobTerminalStatus::Completed,
            "exit code 0\nout",
        );
        second.created_at = MessageTimestamp::UNIX_EPOCH;
        assert_ne!(
            first.created_at, second.created_at,
            "the two builds carry two times"
        );
        assert_ne!(
            serde_json::to_vec(&first).unwrap(),
            serde_json::to_vec(&second).unwrap(),
            "the two record values differ as values"
        );
        assert_eq!(
            starter_job_end_result_digest(&first).unwrap(),
            starter_job_end_result_digest(&second).unwrap()
        );
        // The same digest from the facts alone, as a committed body holds
        // them.
        assert_eq!(
            super::starter_job_end_facts_digest(&first.kind, first.body.as_deref(), &first.blocks)
                .unwrap(),
            starter_job_end_result_digest(&first).unwrap()
        );
    }

    /// A different result is a different digest: another result text, another
    /// terminal status, another job.
    #[test]
    fn a_starter_job_ends_digest_differs_for_a_different_result() {
        let digest = |record: &SystemNoticeMessage| starter_job_end_result_digest(record).unwrap();
        let base = digest(&record(
            "job-1",
            BackgroundJobTerminalStatus::Completed,
            "exit code 0\nout",
        ));
        assert_ne!(
            base,
            digest(&record(
                "job-1",
                BackgroundJobTerminalStatus::Completed,
                "exit code 0\nother"
            ))
        );
        assert_ne!(
            base,
            digest(&record(
                "job-1",
                BackgroundJobTerminalStatus::Failed,
                "exit code 0\nout"
            ))
        );
        assert_ne!(
            base,
            digest(&record(
                "job-2",
                BackgroundJobTerminalStatus::Completed,
                "exit code 0\nout"
            ))
        );
    }
}
