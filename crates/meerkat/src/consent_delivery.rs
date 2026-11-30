//! Consent notices through the durable continuation owner.
//!
//! The issuing approval owner commits one delivery obligation per committed
//! consent transition (Approved, Denied, Withdrawn) in the same conditional
//! row write as the transition, owed to the exact owner scope (hosting
//! domain and session) and the retained work of the admitting run. Each
//! obligation is delivered as a `Host` retained completion in
//! [`CONSENT_DELIVERY_NAMESPACE`], job id `{approval_id}/{transition}`:
//!
//! - [`ConsentNoticeJobSource`] is the approval owner as the job's committed
//!   owner. A governed admission confirms the notice against it, exactly as
//!   it confirms a fork_off or council completion against theirs, and
//!   reports the committed admission back to it, which records the notice's
//!   receipt.
//! - [`ConsentNoticeProjector`] commits the owed notices of one hosting
//!   domain as continuation rows, idempotently by key, one finite page at a
//!   time, when the host's delivery owner runs a round
//!   ([`crate::RuntimeDeliveryHost::project_owed_continuations`]): on its
//!   arming reconcile, every reconcile, every source change and every pass
//!   that settled a continuation row as refused. An obligation committed
//!   without a source change (an unannounced write) waits for the next of
//!   those; the store watch never finds it.
//!
//! A governed runtime admits a notice only through its composition's
//! retained-resume owner (`NativeGrantWorkConfiguration::retained_resume`),
//! as a resume of the work of the run that admitted the consent. The stock
//! composition (`RealmGovernance::Stock`) installs one; a custom composition
//! supplies its own, for example with
//! `ScopedGrantComposition::with_retained_resume`. Without one the notice's
//! admission is never ready (`UnsupportedScope`) and the notice stays owed,
//! unless its run's destination is superseded (below).
//! A resume whose run's destination its session has since superseded (as a
//! later prompt of a stock session supersedes it) is refused for good before
//! any owner is asked, so the notice records `Failed` and approved parked
//! consent is withdrawn.
//!
//! The same rounds watch the issuing owner's parked consent whose approved
//! notice was admitted as an input of one of this domain's sessions: when
//! the runtime reports that input abandoned, superseded or coalesced (read
//! outside the approval owner), no resumed run can take the consent over,
//! and the owner withdraws it after checking the exact parked row, receipt
//! and destination again
//! ([`ApprovalService::settle_consent_notice_input_ended`]). Any other
//! report changes nothing, and so does one abandonment: an input that ended
//! with a failed resumed run, whose committed rounds may have taken it. Its
//! consent stays parked until it expires or its owner withdraws it.
//!
//! There is no consent producer variant and no mirrored job table. The
//! obligation stays owed until its receipt is recorded
//! ([`ApprovalService::settle_consent_delivery`]). The governed admission
//! records it: once the admission is committed, and before its row is
//! acknowledged, the delivery owner reports it
//! ([`crate::RetainedJobSource::admission_committed`]), and the job source
//! records the notice's `Admitted` receipt for that session and input. A
//! retry reports the same admission, whose receipt changes nothing again,
//! and a newly recorded receipt is announced, which starts one more round.
//! A round also records the receipt a committed row's own status proves
//! when no admission recorded it (a row acknowledged before admissions were
//! reported, or one applied for a retired address, which no drain reaches
//! again): `Admitted` for an applied admission, and `Failed` for a row the
//! drain settled as refused. A row still undecided, and a status that cannot
//! be read now, record nothing. The projector reads statuses through the
//! session address resolver, which never reports a session address retired,
//! so a notice whose address a host retired before its admission stays
//! owed.

use std::sync::{Arc, Weak};

use meerkat_core::approval::consent::{
    CONSENT_DELIVERY_NAMESPACE, ConsentDeliveryFacts, ConsentDeliveryReceipt, ConsentReceiptError,
    ParkedNoticeInput, consent_delivery_job_id, parse_consent_delivery_job_id,
};
use meerkat_core::lifecycle::InputId;
use meerkat_core::session_hosting::HostingDomainRef;
use meerkat_core::types::{SystemNoticeKind, SystemNoticeMessage};
use meerkat_core::{
    ApprovalConsentDeliveryState, ApprovalConsentTransition, ApprovalId, ApprovalService, SessionId,
};
use meerkat_runtime::input_state::InputTerminalOutcome;
use meerkat_runtime::terminal_status::InteractionSelector;
use meerkat_runtime::{
    MeerkatMachine, RuntimeDeliveryInbox, RuntimeDriverError, SessionServiceRuntimeExt as _,
};

use crate::{
    ContinuationBody, ContinuationDelivery, ContinuationHandling, ContinuationKey,
    ContinuationObservation, ContinuationOwner, ContinuationOwnerService, ContinuationProducer,
    ContinuationResultRef, ContinuationStatus, OwedContinuationCursor, OwedContinuationProjection,
    RetainedJobFacts, RetainedJobLookup, RetainedJobRecord, RetainedJobSource,
    SessionAddressResolver,
};

/// The continuation producer of consent notices.
pub fn consent_notice_producer() -> ContinuationProducer {
    ContinuationProducer::Host {
        namespace: CONSENT_DELIVERY_NAMESPACE.to_string(),
    }
}

/// The issuing approval owner as the committed owner of the consent notices
/// it owes to sessions of one hosting domain: answers
/// [`CONSENT_DELIVERY_NAMESPACE`] jobs by their `{approval_id}/{transition}`
/// ids from the owner's committed rows. A notice committed for another
/// domain is not this domain's job, whatever its session id.
pub struct ConsentNoticeJobSource {
    approvals: Arc<ApprovalService>,
    domain: HostingDomainRef,
}

impl ConsentNoticeJobSource {
    pub fn new(approvals: Arc<ApprovalService>, domain: HostingDomainRef) -> Self {
        Self { approvals, domain }
    }
}

impl std::fmt::Debug for ConsentNoticeJobSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsentNoticeJobSource")
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl RetainedJobSource for ConsentNoticeJobSource {
    async fn retained_job(
        &self,
        producer: &ContinuationProducer,
        job_id: &str,
    ) -> RetainedJobLookup {
        if *producer != consent_notice_producer() {
            return RetainedJobLookup::Absent;
        }
        let Some((approval_id, transition)) = parse_consent_delivery_job_id(job_id) else {
            return RetainedJobLookup::Absent;
        };
        match self.approvals.consent_delivery(&approval_id, transition) {
            Ok(Some(facts)) if facts.scope.domain == self.domain => {
                RetainedJobLookup::Found(RetainedJobFacts {
                    owner_session_id: facts.scope.session_id,
                    retained_work: Some(facts.retained_work),
                    result_digest: facts.result_digest,
                })
            }
            // Committed for another hosting domain, or not at all: an
            // unknown or unscoped approval, or a transition that never
            // committed.
            Ok(_) => RetainedJobLookup::Absent,
            // An unavailable owner, or a row awaiting reconciliation: retry
            // later, never absent.
            Err(error) => RetainedJobLookup::Unavailable(error.to_string()),
        }
    }

    /// The governed admission of this owner's notice committed as `input_id`
    /// of `session`: record the notice's own receipt, `Admitted` there
    /// ([`ApprovalService::settle_consent_delivery`]). The same receipt again
    /// changes nothing; another receipt that already stands, and a notice
    /// that is no longer owed, are left as they are. An owner that cannot
    /// record it now, or a session other than the notice's destination, is
    /// an error, so the row stays unacknowledged and its next drain reports
    /// the admission again. Any other producer's job is not this owner's.
    async fn admission_committed(
        &self,
        producer: &ContinuationProducer,
        job_id: &str,
        session: &SessionId,
        input_id: &InputId,
    ) -> Result<(), String> {
        if *producer != consent_notice_producer() {
            return Ok(());
        }
        let Some((approval_id, transition)) = parse_consent_delivery_job_id(job_id) else {
            return Ok(());
        };
        record_receipt(
            &self.approvals,
            &approval_id,
            transition,
            ConsentDeliveryReceipt::Admitted {
                session_id: session.clone(),
                input_id: input_id.clone(),
            },
        )
    }
}

/// Why a consent-aware host answers no other owner yet.
#[cfg(feature = "session-store")]
const UNBOUND_SERVICES: &str = "the host has not bound its continuation services yet";

/// Answers the consent namespace from the approval owner and every other
/// job from the host's bound job source. Until the host binds its
/// continuation services, every other job and every host original outside
/// the reserved namespaces is unavailable (retry later), never absent: a
/// delivery drained in that window (for example by the arming reconcile after
/// a restart) stays pending and is decided by the bound owner once bound, as
/// the setup signal (`Unbound`) says. Built only by the session-store runtime
/// delivery host, so it is compiled with it.
#[cfg(feature = "session-store")]
pub(crate) struct ConsentAwareJobSource {
    pub(crate) consent: ConsentNoticeJobSource,
    pub(crate) others: Option<Arc<dyn RetainedJobSource>>,
}

#[cfg(feature = "session-store")]
#[async_trait::async_trait]
impl RetainedJobSource for ConsentAwareJobSource {
    async fn retained_job(
        &self,
        producer: &ContinuationProducer,
        job_id: &str,
    ) -> RetainedJobLookup {
        if *producer == consent_notice_producer() {
            return self.consent.retained_job(producer, job_id).await;
        }
        match &self.others {
            Some(others) => others.retained_job(producer, job_id).await,
            None => RetainedJobLookup::Unavailable(UNBOUND_SERVICES.to_string()),
        }
    }

    /// Host originals come from the host's bound source only, never in a
    /// reserved (Core-owned) namespace such as the consent namespace.
    async fn host_original(&self, namespace: &str, producer_id: &str) -> crate::HostOriginalLookup {
        if crate::is_reserved_host_namespace(namespace) {
            return crate::HostOriginalLookup::Absent;
        }
        match &self.others {
            Some(others) => others.host_original(namespace, producer_id).await,
            None => crate::HostOriginalLookup::Unavailable(UNBOUND_SERVICES.to_string()),
        }
    }

    fn host_original_binder(&self, namespace: &str) -> Option<Arc<dyn crate::HostOriginalBinder>> {
        if crate::is_reserved_host_namespace(namespace) {
            return None;
        }
        self.others.as_ref()?.host_original_binder(namespace)
    }

    /// A consent notice's admission goes to the approval owner, any other
    /// job's to the host's bound source. Unbound, no other job was confirmed
    /// here, so there is nothing to report.
    async fn admission_committed(
        &self,
        producer: &ContinuationProducer,
        job_id: &str,
        session: &SessionId,
        input_id: &InputId,
    ) -> Result<(), String> {
        if *producer == consent_notice_producer() {
            return self
                .consent
                .admission_committed(producer, job_id, session, input_id)
                .await;
        }
        match &self.others {
            Some(others) => {
                others
                    .admission_committed(producer, job_id, session, input_id)
                    .await
            }
            None => Ok(()),
        }
    }
}

/// One entry of a consent round, as the issuing owner's whole-owner
/// discovery reports it, in the round's stable order (its cursor key).
/// Every entry is acted on in the same finite page that visits it; a later
/// kind of entry joins this enumeration rather than another queue.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ConsentRoundEntry {
    /// A committed transition's notice, still owed.
    OwedNotice {
        approval_id: ApprovalId,
        transition: ApprovalConsentTransition,
    },
    /// Parked consent whose approved notice was admitted as an input of one
    /// of this domain's sessions: that input's native terminal can end it.
    AdmittedNoticeInput(ParkedNoticeInput),
}

impl ConsentRoundEntry {
    /// The entry's position in the round.
    fn cursor_key(&self) -> String {
        match self {
            Self::OwedNotice {
                approval_id,
                transition,
            } => format!(
                "notice:{}",
                consent_delivery_job_id(approval_id, *transition)
            ),
            Self::AdmittedNoticeInput(parked) => format!("input:{}", parked.approval_id),
        }
    }
}

/// Commits, for a host's delivery owner, the continuation rows of the
/// consent notices the issuing approval owner owes to sessions of one
/// hosting domain, into the host's delivery inbox. Discovery is the owner's
/// whole-owner enumeration; the projector pages over it in a stable order.
///
/// It keeps the issuing approval owner and the inbox, and holds the host's
/// runtime only weakly, as the host does: the delivery owner's loop holds
/// its host for as long as it runs, so a strong runtime here would keep the
/// loop's own runtime, and with it the runtime's attachment signal, alive.
/// Each page takes the runtime for that page only.
pub struct ConsentNoticeProjector {
    approvals: Arc<ApprovalService>,
    domain: HostingDomainRef,
    jobs: ConsentNoticeJobSource,
    inbox: RuntimeDeliveryInbox,
    runtime: Weak<MeerkatMachine>,
}

impl std::fmt::Debug for ConsentNoticeProjector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsentNoticeProjector")
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

impl ConsentNoticeProjector {
    /// A projector of `approvals`' notices for `domain`, committing into
    /// `inbox` (the inbox the host's delivery owner drains) for `runtime`
    /// (the host's runtime, held weakly).
    pub fn new(
        approvals: Arc<ApprovalService>,
        domain: HostingDomainRef,
        inbox: RuntimeDeliveryInbox,
        runtime: &Arc<MeerkatMachine>,
    ) -> Self {
        Self {
            jobs: ConsentNoticeJobSource::new(Arc::clone(&approvals), domain.clone()),
            approvals,
            domain,
            inbox,
            runtime: Arc::downgrade(runtime),
        }
    }

    /// Changes of the issuing approval owner's consent notice obligations
    /// ([`ApprovalService::subscribe_consent_deliveries`]): every change the
    /// owner announces. Only a wake: a round reads the owner's committed
    /// facts again.
    pub fn subscribe_owed_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.approvals.subscribe_consent_deliveries()
    }

    /// The committed owner of this projector's notices, for the host's
    /// retained-job confirmation: it also records each notice's receipt once
    /// its governed admission commits.
    pub fn job_source(&self) -> ConsentNoticeJobSource {
        ConsentNoticeJobSource::new(Arc::clone(&self.approvals), self.domain.clone())
    }

    /// One page of a round: discover what the owner owes, then act on at
    /// most `limit` entries after `after` in the round's order. A notice
    /// whose row is already committed counts nothing and stays owed until
    /// its receipt, which its admission records; a receipt the row's own
    /// status proves without one is recorded here. An unavailable owner
    /// fails the page, never reports nothing owed; rows the owner could not
    /// reconcile are carried as failures (on the round's first page), so the
    /// owner's next wake starts another round and its discovery reconciles
    /// them again.
    pub async fn project(
        &self,
        after: Option<&OwedContinuationCursor>,
        limit: usize,
    ) -> OwedContinuationProjection {
        let mut projection = OwedContinuationProjection::default();
        let discovery = match self.approvals.owed_consent_deliveries() {
            Ok(discovery) => discovery,
            Err(error) => {
                projection.failures.push(format!(
                    "the consent owner's notices could not be discovered: {error}"
                ));
                return projection;
            }
        };
        if after.is_none() {
            projection
                .failures
                .extend(discovery.unreconciled.iter().map(|approval_id| {
                    format!(
                        "consent approval {approval_id} is not reconciled yet: any notice it \
                         owes stays owed until a later discovery"
                    )
                }));
        }
        let mut entries: Vec<(String, ConsentRoundEntry)> = discovery
            .owed
            .into_iter()
            .map(|(approval_id, transition)| ConsentRoundEntry::OwedNotice {
                approval_id,
                transition,
            })
            .chain(
                discovery
                    .parked_notice_inputs
                    .into_iter()
                    // Only this domain's runtime admitted these inputs, and
                    // only it can report how they ended.
                    .filter(|parked| parked.scope.domain == self.domain)
                    .map(ConsentRoundEntry::AdmittedNoticeInput),
            )
            .map(|entry| (entry.cursor_key(), entry))
            .collect();
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        let start = after.map_or(0, |after| {
            entries.partition_point(|(key, _)| key.as_str() <= after.as_str())
        });
        let end = start.saturating_add(limit).min(entries.len());
        let page = entries.get(start..end).unwrap_or_default();
        if page.is_empty() {
            return projection;
        }
        // This page's custody of the host runtime: the continuation service
        // that commits the page's rows and the page's native reads hold it,
        // and all end with the page.
        let Some(runtime) = self.runtime.upgrade() else {
            projection
                .failures
                .push("the host runtime is gone: its consent notices stay owed".to_string());
            return projection;
        };
        let continuations = ContinuationOwnerService::new(
            self.inbox.clone(),
            Arc::new(SessionAddressResolver),
            Arc::clone(&runtime),
        );
        for (_, entry) in page {
            match entry {
                ConsentRoundEntry::OwedNotice {
                    approval_id,
                    transition,
                } => match self
                    .project_notice(&continuations, approval_id, *transition)
                    .await
                {
                    Ok(true) => projection.committed += 1,
                    Ok(false) => {}
                    Err(error) => projection.failures.push(format!(
                        "consent notice {} was not projected: {error}",
                        consent_delivery_job_id(approval_id, *transition)
                    )),
                },
                ConsentRoundEntry::AdmittedNoticeInput(parked) => {
                    if let Err(error) = self.settle_ended_notice_input(&runtime, parked).await {
                        projection.failures.push(format!(
                            "parked consent {} was not settled for its admitted notice input \
                             {}: {error}",
                            parked.approval_id, parked.input_id
                        ));
                    }
                }
            }
        }
        if end < entries.len()
            && let Some((key, _)) = page.last()
        {
            projection.next = Some(OwedContinuationCursor::new(key.clone()));
        }
        projection
    }

    /// Read, outside the approval owner, how the runtime ended `parked`'s
    /// admitted notice input. An input it abandoned, superseded or coalesced
    /// can never be staged for a resumed run, so the owner withdraws the
    /// parked consent, after checking the exact parked row, its receipt and
    /// the full destination again under its own reservation. An input still
    /// pending, one a run consumed (that run's close decides), one that
    /// ended with a failed resumed run (its run may have taken it), and an
    /// input or session this runtime does not know prove nothing and change
    /// nothing; the next round asks again.
    async fn settle_ended_notice_input(
        &self,
        runtime: &MeerkatMachine,
        parked: &ParkedNoticeInput,
    ) -> Result<(), String> {
        let terminal = match runtime
            .interaction_terminal_status(
                &parked.scope.session_id,
                InteractionSelector::InputId(parked.input_id.clone()),
            )
            .await
        {
            Ok(status) => status.and_then(|sourced| sourced.report.terminal),
            Err(RuntimeDriverError::NotFound { .. } | RuntimeDriverError::NotReady { .. }) => {
                return Ok(());
            }
            Err(error) => return Err(error.to_string()),
        };
        if !terminal.as_ref().is_some_and(ends_notice_input) {
            return Ok(());
        }
        self.approvals
            .settle_consent_notice_input_ended(&parked.approval_id, &parked.scope, &parked.input_id)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// Commit one owed notice's row, owed to its committed scope's session.
    /// `Ok(false)` when it is no longer owed, owed to another hosting
    /// domain, or its row is already committed. The domain-scoped job source
    /// is the one place that decides a notice is this domain's: reading the
    /// notice's record through it finds no other domain's notice, and
    /// neither does an admission's confirmation.
    ///
    /// A committed row whose own status proves a receipt no admission
    /// recorded ([`settled_receipt`]) has it recorded here; the row's content
    /// is bound to this notice's, so no other row settles it. A status that
    /// proves nothing, or that cannot be read now, records nothing.
    async fn project_notice(
        &self,
        continuations: &ContinuationOwnerService,
        approval_id: &ApprovalId,
        transition: ApprovalConsentTransition,
    ) -> Result<bool, String> {
        let Some(facts) = self
            .approvals
            .consent_delivery(approval_id, transition)
            .map_err(|error| error.to_string())?
        else {
            return Ok(false);
        };
        if facts.state != ApprovalConsentDeliveryState::Owed {
            return Ok(false);
        }
        let job_id = consent_delivery_job_id(approval_id, transition);
        let Some(record) =
            RetainedJobRecord::from_owner(&self.jobs, consent_notice_producer(), job_id.clone())
                .await?
        else {
            return Ok(false);
        };
        let owner = ContinuationOwner::Session {
            session_id: facts.scope.session_id.clone(),
        };
        let delivery = consent_notice_delivery(&job_id, approval_id, transition, &facts)?;
        match continuations
            .observe_retained_completion(&owner, &delivery, &record)
            .await
        {
            Ok(ContinuationObservation::NotSubmitted) => {}
            Ok(ContinuationObservation::Matched { status, .. }) => {
                if let Some(receipt) = settled_receipt(status) {
                    record_receipt(&self.approvals, approval_id, transition, receipt)?;
                }
                return Ok(false);
            }
            Err(error) => return Err(error.to_string()),
        }
        continuations
            .submit_retained_completion(&owner, delivery, &record, now_ms())
            .await
            .map(|_| true)
            .map_err(|error| error.to_string())
    }
}

/// The receipt a committed notice row's own status proves: `Admitted` as one
/// input of a session once the admission index applied it (acknowledged or
/// not yet), and `Failed` once the drain settled the row as refused, which
/// is final. A row still pending without an applied admission proves
/// nothing. A stranded row records nothing either: the projector reads
/// statuses through the session address resolver, which never reports a
/// session address retired, so it never reads a notice's row as stranded.
///
/// A refused row is read as never delivered: within one composition the
/// drain confirms the job again before it reads the admission index. Only a
/// changed composition (another hosting domain, or a host without consent
/// notices draining the same inbox) can refuse a row whose admission
/// applied; its `Failed` receipt then withdraws approved parked consent,
/// which fails safe.
fn settled_receipt(status: ContinuationStatus) -> Option<ConsentDeliveryReceipt> {
    match status {
        ContinuationStatus::Applied { session, input, .. }
        | ContinuationStatus::Pending {
            admitted: Some((session, input)),
            ..
        } => Some(ConsentDeliveryReceipt::Admitted {
            session_id: session,
            input_id: input,
        }),
        ContinuationStatus::Refused { reason, .. } => Some(ConsentDeliveryReceipt::Failed {
            reason: format!("its delivery was settled as refused ({reason:?})"),
        }),
        ContinuationStatus::Pending { admitted: None, .. }
        | ContinuationStatus::Stranded { .. }
        | ContinuationStatus::NotCommitted => None,
    }
}

/// Record `receipt` for `approval_id`'s `transition` notice. The same receipt
/// again changes nothing; another receipt that already stands, and a notice
/// that is not owed, are left as they are. A receipt naming another
/// destination, or an owner that cannot record it now, is an error: nothing
/// is recorded.
fn record_receipt(
    approvals: &ApprovalService,
    approval_id: &ApprovalId,
    transition: ApprovalConsentTransition,
    receipt: ConsentDeliveryReceipt,
) -> Result<(), String> {
    match approvals.settle_consent_delivery(approval_id, transition, receipt) {
        Ok(_)
        | Err(ConsentReceiptError::Conflicting { .. } | ConsentReceiptError::NotOwed { .. }) => {
            Ok(())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// The continuation of one committed consent transition's notice: keyed by
/// its job id, naming the approval owner's committed digest, with a body
/// that depends on nothing else, so every submission is the same content.
fn consent_notice_delivery(
    job_id: &str,
    approval_id: &ApprovalId,
    transition: ApprovalConsentTransition,
    facts: &ConsentDeliveryFacts,
) -> Result<ContinuationDelivery, String> {
    Ok(ContinuationDelivery {
        key: ContinuationKey::new(format!("consent:{job_id}"))
            .map_err(|error| error.to_string())?,
        result: ContinuationResultRef {
            producer: consent_notice_producer(),
            producer_id: job_id.to_string(),
            result_digest: facts.result_digest.clone(),
            summary: None,
        },
        body: ContinuationBody::notice(SystemNoticeMessage::new(
            SystemNoticeKind::Generic,
            format!(
                "Consent for approval {approval_id} was {}.",
                transition.as_str()
            ),
        )),
        handling: ContinuationHandling::Queue,
    })
}

/// Whether the runtime's terminal of an admitted notice input means no
/// resumed run can take its parked consent over: it was abandoned, or
/// superseded or coalesced into another input, which never inherits the
/// consent. A consumed input proves nothing here (the close of the run that
/// consumed it decides), and neither does any other terminal.
///
/// One abandonment proves nothing either: an input that ended with a failed
/// resumed run (`ResumedRunFailed`). That run continued from its committed
/// rounds, which may have taken the input, so "never taken by a run" is not
/// true of it. It is read as a consumed input is: nothing is concluded. No
/// agent run scope closes for a run the runtime settled that way, so
/// nothing else settles the consent then: it stays parked until it expires
/// or its own owner withdraws it. It is not withdrawn because of that
/// failure, and it is not granted by it. A notice input a run consumed and
/// whose run a crash interrupted is in the same position.
fn ends_notice_input(terminal: &InputTerminalOutcome) -> bool {
    match terminal {
        InputTerminalOutcome::Abandoned {
            reason: meerkat_runtime::input_state::InputAbandonReason::ResumedRunFailed,
        } => false,
        InputTerminalOutcome::Abandoned { .. }
        | InputTerminalOutcome::Superseded { .. }
        | InputTerminalOutcome::Coalesced { .. } => true,
        _ => false,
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

#[cfg(test)]
mod tests {
    use meerkat_core::lifecycle::InputId;
    use meerkat_runtime::input_state::{InputAbandonReason, InputTerminalOutcome};

    use super::ends_notice_input;

    /// Every abandonment but one, a supersession and a coalescing end a
    /// parked consent's notice input; a consumption does not. The one
    /// abandonment that concludes nothing is the end of an input with a
    /// failed resumed run: that run's committed rounds may have taken the
    /// input, so it is read as a consumed input is, and the consent is
    /// neither withdrawn nor granted because of it.
    #[test]
    fn only_an_input_no_run_can_take_ends_its_parked_consent() {
        for (reason, ends) in [
            (InputAbandonReason::Retired, true),
            (InputAbandonReason::Reset, true),
            (InputAbandonReason::Stopped, true),
            (InputAbandonReason::Destroyed, true),
            (InputAbandonReason::Cancelled, true),
            (
                InputAbandonReason::MaxAttemptsExhausted { attempts: 3 },
                true,
            ),
            (InputAbandonReason::NeverExecuted, true),
            (InputAbandonReason::ToolProcessInterrupted, true),
            (InputAbandonReason::RequeueExpired, true),
            (InputAbandonReason::ResumeRefused, true),
            (InputAbandonReason::ResumedRunFailed, false),
        ] {
            assert_eq!(
                ends_notice_input(&InputTerminalOutcome::Abandoned {
                    reason: reason.clone()
                }),
                ends,
                "{reason:?}"
            );
        }
        assert!(ends_notice_input(&InputTerminalOutcome::Superseded {
            superseded_by: InputId::new(),
        }));
        assert!(ends_notice_input(&InputTerminalOutcome::Coalesced {
            aggregate_id: InputId::new(),
        }));
        assert!(!ends_notice_input(&InputTerminalOutcome::Consumed));
    }
}

#[cfg(all(test, feature = "session-store"))]
#[allow(clippy::expect_used)]
mod host_original_tests {
    use std::sync::Arc;

    use meerkat_core::SessionId;
    use meerkat_core::session_hosting::HostingPaths;

    use super::{ConsentAwareJobSource, ConsentNoticeJobSource};
    use crate::{
        BoundHostOriginal, ContinuationDelivery, ContinuationHandling, ContinuationKey,
        ContinuationOwner, ContinuationProducer, ContinuationResultRef, HostOriginalBinder,
        HostOriginalBinderReadiness, HostOriginalFacts, HostOriginalLookup, HostOriginalRef,
        HostOriginalRefusal, HostOriginalSettlement, RetainedJobLookup, RetainedJobSource,
    };

    /// A host source that claims every host original and offers a binder for
    /// every namespace.
    struct ClaimsEverything(HostOriginalFacts);

    #[async_trait::async_trait]
    impl RetainedJobSource for ClaimsEverything {
        async fn retained_job(
            &self,
            _producer: &ContinuationProducer,
            _job_id: &str,
        ) -> RetainedJobLookup {
            RetainedJobLookup::Absent
        }

        async fn host_original(&self, _namespace: &str, _producer_id: &str) -> HostOriginalLookup {
            HostOriginalLookup::Found(self.0.clone())
        }

        fn host_original_binder(&self, _namespace: &str) -> Option<Arc<dyn HostOriginalBinder>> {
            Some(Arc::new(InertBinder))
        }
    }

    struct InertBinder;

    #[async_trait::async_trait]
    impl HostOriginalBinder for InertBinder {
        async fn bind(
            &self,
            _original: &HostOriginalRef,
            _session: &SessionId,
            _input: meerkat_runtime::Input,
        ) -> Result<BoundHostOriginal, HostOriginalRefusal> {
            Err(HostOriginalRefusal::NotOwned)
        }

        async fn readiness(
            &self,
            _namespace: &str,
            _owner: &ContinuationOwner,
        ) -> HostOriginalBinderReadiness {
            HostOriginalBinderReadiness::Ready
        }

        fn retain_unresolved(&self, _settlement: Box<dyn HostOriginalSettlement>, _detail: &str) {}
    }

    fn facts() -> HostOriginalFacts {
        HostOriginalFacts::new(
            ContinuationOwner::Session {
                session_id: SessionId::new(),
            },
            ContinuationDelivery {
                key: ContinuationKey::new("ingest:1").expect("key"),
                result: ContinuationResultRef {
                    producer: ContinuationProducer::Host {
                        namespace: "app.ingest".into(),
                    },
                    producer_id: "observation-1".into(),
                    result_digest: "sha256:observation-1".into(),
                    summary: None,
                },
                body: "a new item arrived".into(),
                handling: ContinuationHandling::Queue,
            },
            meerkat_runtime::OriginalWorkRef {
                authority: meerkat_core::PrincipalRef::in_domain(
                    meerkat_core::PrincipalKind::ServiceAccount,
                    "collector",
                    meerkat_core::TrustDomainId::new("host-test").expect("domain"),
                )
                .expect("qualified"),
                work: meerkat_authorization_contracts::evidence::EvidenceId::new("observation-1")
                    .expect("work id"),
            },
        )
    }

    /// The consent-aware composition forwards host originals and their binder
    /// to the host's source, but never in a reserved (Core-owned) namespace,
    /// the consent namespace included, whatever the host's source claims.
    #[tokio::test]
    async fn the_consent_aware_source_never_forwards_a_reserved_namespace() {
        let lock_dir = "/tmp/consent-aware-host-original-test";
        let domain = HostingPaths {
            hosting_lock_dir: lock_dir.into(),
            cold_delivery_lock: format!("{lock_dir}/cold-delivery.lock").into(),
            database: None,
        }
        .domain_ref();
        let facts = facts();
        let source = ConsentAwareJobSource {
            consent: ConsentNoticeJobSource::new(
                Arc::new(meerkat_core::ApprovalService::new()),
                domain,
            ),
            others: Some(Arc::new(ClaimsEverything(facts.clone()))),
        };
        assert_eq!(
            source.host_original("app.ingest", "observation-1").await,
            HostOriginalLookup::Found(facts)
        );
        assert!(source.host_original_binder("app.ingest").is_some());
        for reserved in [
            meerkat_core::approval::consent::CONSENT_DELIVERY_NAMESPACE,
            "meerkat.other",
        ] {
            assert_eq!(
                source.host_original(reserved, "observation-1").await,
                HostOriginalLookup::Absent,
                "{reserved}"
            );
            assert!(
                source.host_original_binder(reserved).is_none(),
                "{reserved}"
            );
        }
    }

    fn unbound_source() -> ConsentAwareJobSource {
        let lock_dir = "/tmp/consent-aware-unbound-test";
        ConsentAwareJobSource {
            consent: ConsentNoticeJobSource::new(
                Arc::new(meerkat_core::ApprovalService::new()),
                HostingPaths {
                    hosting_lock_dir: lock_dir.into(),
                    cold_delivery_lock: format!("{lock_dir}/cold-delivery.lock").into(),
                    database: None,
                }
                .domain_ref(),
            ),
            others: None,
        }
    }

    /// Before the host binds its continuation services, a host original
    /// outside the reserved namespaces is unavailable (retry later), never
    /// absent: a delivery drained in that window stays pending, as the
    /// readiness signal (`Unbound`) promises. A reserved namespace stays
    /// absent.
    #[tokio::test]
    async fn an_unbound_consent_aware_source_answers_a_host_original_unavailable() {
        let source = unbound_source();
        assert!(
            matches!(
                source.host_original("app.ingest", "observation-1").await,
                HostOriginalLookup::Unavailable(_)
            ),
            "unavailable until the host binds its services, never absent"
        );
        assert!(source.host_original_binder("app.ingest").is_none());
        assert_eq!(
            source
                .host_original(
                    meerkat_core::approval::consent::CONSENT_DELIVERY_NAMESPACE,
                    "observation-1"
                )
                .await,
            HostOriginalLookup::Absent,
            "a reserved namespace is never anyone's"
        );
    }

    /// The retained-completion twin: before the host binds its continuation
    /// services, another producer's job is unavailable (retry later), never
    /// absent, so its retained completion stays pending instead of being
    /// refused.
    #[tokio::test]
    async fn an_unbound_consent_aware_source_answers_another_producers_job_unavailable() {
        let source = unbound_source();
        assert!(
            matches!(
                source
                    .retained_job(&ContinuationProducer::ForkOff, "job-1")
                    .await,
                RetainedJobLookup::Unavailable(_)
            ),
            "unavailable until the host binds its services, never absent"
        );
    }
}
