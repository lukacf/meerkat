//! Rows of approval-carried governed child grants: holding an access offer,
//! executing it, and retiring its branch, over the real generated grant and
//! decision owners and the host seams' fakes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meerkat_authorization::clock::{
    LocalAuthorizationClock, LocalAuthorizationTime, LocalClockError,
};
use meerkat_authorization::grants::{
    ChildApprovalRule, ChildGrantOutcome, ChildGrantValidity, GrantDeviceTrust, GrantOwnerStore,
    LocalGrantAuthority, LocalGrantConfiguration,
};
use meerkat_authorization::publication::LocalAuthorizationPublication;
use meerkat_authorization_contracts::constraints::{
    AudienceRef, DelegationDepth, ExactRestriction, ExecutionRestrictions, LifetimeRestriction,
    ProcessorRef, ResourceDomain,
};
use meerkat_authorization_contracts::evidence::{
    EvidenceDigest, EvidenceId, HistoricalEvidenceRef,
};
use meerkat_authorization_contracts::grant_mutation::{
    ControllerCustodyRefusal, ControllerGrantMutationCustody,
};
use meerkat_authorization_contracts::protocol::ContractRequirements;
use meerkat_authorization_contracts::resource::ResourceRef;
use meerkat_authorization_contracts::work_association::{
    GrantLineageRef, GrantTarget, InputAuthorityAssociation, InputAuthorityAssociationCandidate,
    NativeWorkTarget, OriginalWorkRef, QualifiedIngressNamespace, TargetGrantLineage,
    WorkAuthorityBasis,
};
use meerkat_core::approval::consent::{
    AuthenticatedApprover, ConsentEligibility, ConsentEligibilityAnswer, ConsentIneligible,
};
use meerkat_core::approval::decision::{
    ApproverId, AttestedDecision, DecisionCleanup, DecisionId, DecisionIngress, DecisionPhase,
    DecisionReference, DecisionStore, InMemoryDecisionStore, PresentationAudience,
    PresentationRecord, StoredDecision,
};
use meerkat_core::approval::{ApprovalAssurance, ApprovalConsentDeliveryState};
use meerkat_core::connection::RealmId;
use meerkat_core::time_compat::Instant;
use meerkat_core::{AdmissionGuard, PrincipalKind, PrincipalRef, TrustDomainId};

use super::offer::{
    AccessOfferArguments, AccessOfferError, CallingWork, OperationArguments,
    branch_controller_intent,
};
use super::*;
use crate::decision::{
    DecisionApproverCurrentness, DecisionClockError, DecisionExecutor, DecisionExecutorLoop,
    DecisionPassOutcome,
};
use crate::input_authority::GovernedPeerOrigin;

const DOMAIN: &str = "approval-grants";
const SERVER: &str = "records";
const TOOL: &str = "query";
const APPROVER: &str = "data-owner";
const MINUTE_MS: u64 = 60 * 1000;

fn principal(kind: PrincipalKind, value: &str) -> PrincipalRef {
    PrincipalRef::in_domain(kind, value, TrustDomainId::new(DOMAIN).expect("domain"))
        .expect("qualified principal")
}

fn agent(value: &str) -> PrincipalRef {
    principal(PrincipalKind::ServiceAccount, value)
}

fn requester() -> PrincipalRef {
    principal(PrincipalKind::Human, "requester")
}

fn data_agent() -> PrincipalRef {
    agent("data-agent")
}

fn owner_agent() -> PrincipalRef {
    agent("owner-agent")
}

fn host_ingress() -> PrincipalRef {
    agent("host-ingress")
}

fn id(value: &str) -> EvidenceId {
    EvidenceId::new(value).expect("bounded identifier")
}

fn approver() -> ApproverId {
    ApproverId::new(APPROVER).expect("approver id")
}

fn reference(value: &str) -> DecisionReference {
    DecisionReference::new(value).expect("reference")
}

fn real_now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after the epoch")
            .as_millis(),
    )
    .expect("milliseconds fit")
}

/// The host's wall clock, moved forward by an offset the rows set: both the
/// grant owner and the decision owner read it.
#[derive(Default)]
struct TestClock {
    unavailable: AtomicBool,
    offset_ms: AtomicU64,
}

impl TestClock {
    fn advance(&self, ms: u64) {
        self.offset_ms.fetch_add(ms, Ordering::SeqCst);
    }

    fn now(&self) -> u64 {
        real_now_ms() + self.offset_ms.load(Ordering::SeqCst)
    }
}

impl LocalAuthorizationClock for TestClock {
    fn now(&self) -> Result<LocalAuthorizationTime, LocalClockError> {
        Ok(LocalAuthorizationTime {
            unix_ms: TestClock::now(self),
            monotonic: Instant::now()
                + std::time::Duration::from_millis(self.offset_ms.load(Ordering::SeqCst)),
        })
    }
}

impl crate::decision::DecisionClock for TestClock {
    fn now_ms(&self) -> Result<u64, DecisionClockError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(DecisionClockError);
        }
        Ok(TestClock::now(self))
    }
}

/// A grant custody that vetoes nothing.
struct AnyCustody;

impl ControllerGrantMutationCustody for AnyCustody {
    fn with_unreferenced_controller_grant<T, E>(
        &mut self,
        _reference: &GrantLineageRef,
        mutate: impl FnOnce() -> Result<T, E>,
    ) -> Result<Result<T, E>, ControllerCustodyRefusal> {
        Ok(mutate())
    }
}

/// The native custody of a runtime whose branches run no unfinished work.
/// It takes the grant log's fence without waiting, as the runtime's does.
struct Custody;

impl ApprovalControllerCustody for Custody {
    fn revoke_controller(
        &self,
        grants: &LocalGrantAuthority,
        issuer: &PrincipalRef,
        grant: &GrantLineageRef,
    ) -> Result<(), meerkat_authorization::grants::GrantRefusal> {
        let guard =
            AdmissionGuard::try_acquire(grants.admission_fences()).map_err(
                |refusal| match refusal {
                    meerkat_core::AdmissionRefusal::InProgress => {
                        meerkat_authorization::grants::GrantRefusal::AdmissionFence
                    }
                    meerkat_core::AdmissionRefusal::Unavailable(_) => {
                        meerkat_authorization::grants::GrantRefusal::Unavailable
                    }
                },
            )?;
        grants.revoke(&guard, issuer, grant, &mut AnyCustody)
    }
}

/// The host's approval branches, recorded: which grantees it can branch
/// (and on which controller lineage), which branches were opened and
/// retired, and every call Core made. It seats nothing (or refuses the seat
/// for good, `seat_refused`): these rows stop before an approved work runs.
/// While `listing_unavailable` it cannot list every open branch (as a host
/// that would have to wake a dormant mob to list its branches), and while
/// `retire_refused` it refuses for good to retire a branch, which stays open.
#[derive(Default)]
struct Branches {
    bases: Mutex<HashMap<String, ApprovalGranteeBasis>>,
    opened: Mutex<Vec<ApprovalBranchRequest>>,
    retired: Mutex<Vec<ApprovalBranchKey>>,
    calls: Mutex<Vec<&'static str>>,
    seat_refused: AtomicBool,
    admitted: Mutex<Option<(ApprovalBranchKey, meerkat_core::SessionId)>>,
    admission_unavailable: AtomicBool,
    listing_unavailable: AtomicBool,
    retire_refused: AtomicBool,
}

impl Branches {
    fn can_branch(&self, grantee: &PrincipalRef, basis: ApprovalGranteeBasis) {
        self.bases
            .lock()
            .expect("bases")
            .insert(grantee.id.as_str().to_owned(), basis);
    }

    fn opened(&self) -> Vec<ApprovalBranchRequest> {
        self.opened.lock().expect("opened").clone()
    }

    fn retired(&self) -> Vec<DecisionId> {
        self.retired
            .lock()
            .expect("retired")
            .iter()
            .map(|key| key.decision.clone())
            .collect()
    }

    fn call(&self, call: &'static str) {
        self.calls.lock().expect("calls").push(call);
    }

    /// Every call Core made of the host's branches, in order.
    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().expect("calls").clone()
    }
}

#[async_trait]
impl ApprovalBranchHost for Branches {
    fn grantee_basis(&self, grantee: &PrincipalRef) -> Option<ApprovalGranteeBasis> {
        self.call("grantee_basis");
        self.bases
            .lock()
            .expect("bases")
            .get(grantee.id.as_str())
            .cloned()
    }

    async fn open(&self, request: &ApprovalBranchRequest) -> Result<(), ApprovalBranchError> {
        self.call("open");
        self.opened.lock().expect("opened").push(request.clone());
        Ok(())
    }

    async fn admission(
        &self,
        key: &ApprovalBranchKey,
    ) -> Result<Option<ApprovedWorkAdmission>, ApprovalBranchError> {
        if self.admission_unavailable.load(Ordering::SeqCst) {
            return Err(ApprovalBranchError::Unavailable(
                "input owner unavailable".into(),
            ));
        }
        Ok(self
            .admitted
            .lock()
            .expect("admission")
            .as_ref()
            .filter(|(known, _)| known == key)
            .map(|(_, session)| {
                ApprovedWorkAdmission::new(
                    session.clone(),
                    "accepted-input".into(),
                    Box::pin(std::future::pending()),
                )
            }))
    }

    async fn seat(
        &self,
        _key: &ApprovalBranchKey,
    ) -> Result<ApprovalBranchSeat, ApprovalBranchError> {
        self.call("seat");
        if self.seat_refused.load(Ordering::SeqCst) {
            return Err(ApprovalBranchError::Refused(
                "the branch cannot run the approved work".into(),
            ));
        }
        Err(ApprovalBranchError::Unavailable(
            "no seat in these rows".into(),
        ))
    }

    fn enroll(
        &self,
        _association: &InputAuthorityAssociation,
    ) -> Result<
        Option<Box<dyn crate::input_admission_custody::NativeInputAdmissionCustody>>,
        ApprovalBranchError,
    > {
        self.call("enroll");
        Err(ApprovalBranchError::Unavailable(
            "no enrollment in these rows".into(),
        ))
    }

    async fn admit(
        &self,
        _key: &ApprovalBranchKey,
        _input: crate::input::Input,
        _custody: Option<Box<dyn crate::input_admission_custody::NativeInputAdmissionCustody>>,
    ) -> Result<ApprovedWorkAdmission, ApprovalBranchError> {
        self.call("admit");
        Err(ApprovalBranchError::Unavailable(
            "no admission in these rows".into(),
        ))
    }

    async fn retire(&self, key: &ApprovalBranchKey) -> Result<(), ApprovalBranchError> {
        self.call("retire");
        if self.retire_refused.load(Ordering::SeqCst) {
            return Err(ApprovalBranchError::Refused(
                "the host keeps this branch".into(),
            ));
        }
        self.retired.lock().expect("retired").push(key.clone());
        Ok(())
    }

    async fn open_branches(&self) -> Result<Vec<ApprovalBranchKey>, ApprovalBranchError> {
        self.call("open_branches");
        if self.listing_unavailable.load(Ordering::SeqCst) {
            return Err(ApprovalBranchError::Unavailable(
                "a mob holding branches is not loaded".into(),
            ));
        }
        let retired = self.retired.lock().expect("retired").clone();
        Ok(self
            .opened()
            .into_iter()
            .map(|request| request.key)
            .filter(|decision| !retired.contains(decision))
            .collect())
    }
}

/// The host's requester reply route, recorded. It delivers once per reply id
/// (the same text again answers the first delivery's receipt, another text is
/// refused), and fails the next `delivery_failures` deliveries as not now.
/// While `notices_down` it cannot tell an origin anything now.
struct Route {
    deliverable: AtomicBool,
    notices: Mutex<Vec<(DecisionId, AccessOutcome)>>,
    notices_down: AtomicBool,
    delivery_failures: AtomicU64,
    deliveries: Mutex<HashMap<String, (String, ReplyReceipt)>>,
    delivered: Mutex<Vec<String>>,
}

impl Default for Route {
    fn default() -> Self {
        Self {
            deliverable: AtomicBool::new(true),
            notices: Mutex::new(Vec::new()),
            notices_down: AtomicBool::new(false),
            delivery_failures: AtomicU64::new(0),
            deliveries: Mutex::new(HashMap::new()),
            delivered: Mutex::new(Vec::new()),
        }
    }
}

impl Route {
    /// Every origin notice delivered, in order.
    fn notices(&self) -> Vec<(DecisionId, AccessOutcome)> {
        self.notices.lock().expect("notices").clone()
    }

    /// Every reply text delivered to a requester, in order.
    fn delivered(&self) -> Vec<String> {
        self.delivered.lock().expect("delivered").clone()
    }
}

#[async_trait]
impl RequesterReplyRoute for Route {
    fn can_deliver(&self, _origin: &ApprovalOrigin) -> bool {
        self.deliverable.load(Ordering::SeqCst)
    }

    async fn deliver(
        &self,
        _origin: &ApprovalOrigin,
        reply: &EvidenceId,
        text: &str,
    ) -> Result<ReplyReceipt, ReplyRouteError> {
        if self
            .delivery_failures
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            return Err(ReplyRouteError::Unavailable(
                "the requester's channel is down".into(),
            ));
        }
        let mut deliveries = self.deliveries.lock().expect("deliveries");
        if let Some((delivered, receipt)) = deliveries.get(reply.as_str()) {
            return if delivered == text {
                Ok(receipt.clone())
            } else {
                Err(ReplyRouteError::AlreadyDelivered)
            };
        }
        let receipt = ReplyReceipt {
            delivery: format!("delivery-{}", deliveries.len() + 1),
        };
        deliveries.insert(
            reply.as_str().to_owned(),
            (text.to_owned(), receipt.clone()),
        );
        self.delivered
            .lock()
            .expect("delivered")
            .push(text.to_owned());
        Ok(receipt)
    }

    async fn notify_origin(
        &self,
        _origin: &ApprovalOrigin,
        decision: &DecisionId,
        outcome: AccessOutcome,
    ) -> Option<ApprovalConsentDeliveryState> {
        if self.notices_down.load(Ordering::SeqCst) {
            return None;
        }
        self.notices
            .lock()
            .expect("notices")
            .push((decision.clone(), outcome));
        Some(ApprovalConsentDeliveryState::Failed {
            reason: format!("origin told: {}", outcome.as_str()),
        })
    }
}

struct Eligible;

impl ConsentEligibility for Eligible {
    fn check_current(&self) -> Result<(), ConsentIneligible> {
        Ok(())
    }
}

/// The host's approvers: every decider is current.
struct Approvers;

impl DecisionApproverCurrentness for Approvers {
    fn approver_answer(&self, _decision: &StoredDecision) -> ConsentEligibilityAnswer {
        ConsentEligibilityAnswer::Eligible(Arc::new(Eligible))
    }
}

/// One host's approval-carried grants: the generated grant and decision
/// owners on one clock, the offering grant under the owner's child rule,
/// the asking agent's controller grant, and the host seams' fakes.
struct Fixture {
    clock: Arc<TestClock>,
    owner: Arc<LocalGrantAuthority>,
    decisions: crate::decision::DurableDecisionService,
    branches: Arc<Branches>,
    route: Arc<Route>,
    _custody: Arc<dyn ApprovalControllerCustody>,
    grants: ApprovalGrants,
    /// The owner's delegation to its agent: the offering grant.
    offering: Vec<GrantLineageRef>,
    /// The asking agent's controller grant.
    controller: Vec<GrantLineageRef>,
    /// The grant owner's journal, when the owner is durable.
    grant_store: Option<Arc<dyn GrantOwnerStore>>,
}

/// How the fixture's grants are issued, and which owners and seams it
/// composes.
struct Terms {
    /// The offering grant's subject.
    offering_subject: Option<PrincipalRef>,
    /// The offering grant's child rule.
    rule: bool,
    /// The offering grant's lifetime.
    offering_lifetime: Option<LifetimeRestriction>,
    /// The offering grant's processors and audiences bounds.
    offering_processors: Option<ExactRestriction<ProcessorRef>>,
    offering_audiences: Option<ExactRestriction<AudienceRef>>,
    /// The asking agent's controller grant's subject.
    controller_subject: Option<PrincipalRef>,
    /// The asking agent's controller grant's remaining depth.
    controller_depth: u32,
    /// The native custody that revokes a branch's controller grant.
    custody: Option<Arc<dyn ApprovalControllerCustody>>,
    /// The decision store (the in-memory store by default).
    store: Option<Arc<dyn DecisionStore>>,
    /// The grant owner's journal: a durable owner over it, when set.
    grant_store: Option<Arc<dyn GrantOwnerStore>>,
    /// The host's approvers, composed into the grant owner's use-time
    /// currentness ([`DecisionApprovalUseCurrentness`]), when set.
    use_approvers: Option<Arc<dyn DecisionApproverCurrentness>>,
}

impl Default for Terms {
    fn default() -> Self {
        Self {
            offering_subject: None,
            rule: true,
            offering_lifetime: None,
            offering_processors: None,
            offering_audiences: None,
            controller_subject: None,
            controller_depth: 1,
            custody: None,
            store: None,
            grant_store: None,
            use_approvers: None,
        }
    }
}

fn grant_configuration() -> LocalGrantConfiguration {
    LocalGrantConfiguration {
        root: agent("grant-root"),
        namespace: id("approval-grants"),
        generation: 1,
    }
}

/// The grant owner's journal, whose appends end uncertain while `uncertain`:
/// nothing is written, and the owner becomes unavailable until it restarts.
#[derive(Default)]
struct UncertainJournal {
    inner: meerkat_authorization::grants::InMemoryGrantOwnerStore,
    uncertain: AtomicBool,
    child_fault: Mutex<Option<ChildFault>>,
}

#[derive(Clone, Copy)]
enum ChildFault {
    Refused,
    UncertainBeforeWrite,
    LostAcknowledgment,
}

impl GrantOwnerStore for UncertainJournal {
    fn load(
        &self,
    ) -> Result<
        Option<meerkat_authorization::grants::DurableGrantOwner>,
        meerkat_authorization::grants::GrantStoreError,
    > {
        self.inner.load()
    }

    fn create(
        &self,
        guard: &AdmissionGuard,
        identity: &meerkat_authorization::grants::GrantOwnerIdentity,
    ) -> Result<(), meerkat_authorization::grants::GrantStoreError> {
        self.inner.create(guard, identity)
    }

    fn append(
        &self,
        guard: &AdmissionGuard,
        change: &meerkat_authorization::grants::GrantOwnerChange,
    ) -> Result<(), meerkat_authorization::grants::GrantStoreError> {
        if self.uncertain.load(Ordering::SeqCst) {
            return Err(meerkat_authorization::grants::GrantStoreError::Uncertain);
        }
        // The two setup roots and the branch controller are acknowledged
        // normally. Interrupt just the approval-carried child's append.
        if change.revision() == 4
            && let Some(fault) = self.child_fault.lock().expect("child fault").take()
        {
            use meerkat_authorization::grants::GrantStoreError;
            if matches!(fault, ChildFault::Refused) {
                return Err(GrantStoreError::Refused);
            }
            if matches!(fault, ChildFault::LostAcknowledgment) {
                self.inner.append(guard, change)?;
            }
            return Err(GrantStoreError::Uncertain);
        }
        self.inner.append(guard, change)
    }

    fn release(&self) {
        self.inner.release();
    }
}

/// The grant owner's journal on a realm's grant log in a fresh directory,
/// which appends only under the log's admission fence, counting every
/// append it is asked for.
struct FencedJournal {
    _directory: tempfile::TempDir,
    fence: meerkat_core::AdmissionFence,
    path: std::path::PathBuf,
    inner: meerkat_authorization::grants::FileGrantOwnerStore,
    appends: AtomicU64,
}

impl FencedJournal {
    fn new() -> Arc<Self> {
        let directory = tempfile::tempdir().expect("tempdir");
        let fence = meerkat_core::AdmissionFence::realm(directory.path(), &realm()).expect("fence");
        let path = fence
            .directory()
            .join("authorization")
            .join("grant-owner.jsonl");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        let inner = meerkat_authorization::grants::FileGrantOwnerStore::new(
            &path,
            meerkat_authorization::grants::GrantLogFence::Realm(fence.clone()),
        );
        Arc::new(Self {
            _directory: directory,
            fence,
            path,
            inner,
            appends: AtomicU64::new(0),
        })
    }

    /// An admission's hold of the log's fence.
    fn hold(&self) -> meerkat_core::AdmissionHold {
        meerkat_core::AdmissionHold::try_acquire(vec![self.fence.clone()])
            .expect("an admission holds the log's fence")
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.path).expect("the grant log")
    }

    /// How many appends the journal was asked for.
    fn appends(&self) -> u64 {
        self.appends.load(Ordering::SeqCst)
    }
}

impl GrantOwnerStore for FencedJournal {
    fn load(
        &self,
    ) -> Result<
        Option<meerkat_authorization::grants::DurableGrantOwner>,
        meerkat_authorization::grants::GrantStoreError,
    > {
        self.inner.load()
    }

    fn create(
        &self,
        guard: &AdmissionGuard,
        identity: &meerkat_authorization::grants::GrantOwnerIdentity,
    ) -> Result<(), meerkat_authorization::grants::GrantStoreError> {
        self.inner.create(guard, identity)
    }

    fn append(
        &self,
        guard: &AdmissionGuard,
        change: &meerkat_authorization::grants::GrantOwnerChange,
    ) -> Result<(), meerkat_authorization::grants::GrantStoreError> {
        self.appends.fetch_add(1, Ordering::SeqCst);
        self.inner.append(guard, change)
    }

    fn release(&self) {
        self.inner.release();
    }

    fn admission_fence(&self) -> Option<meerkat_core::AdmissionFence> {
        self.inner.admission_fence()
    }
}

/// The host's composition of approval-carried grants over these owners and
/// seams.
fn compose(
    decisions: &crate::decision::DurableDecisionService,
    owner: &Arc<LocalGrantAuthority>,
    branches: &Arc<Branches>,
    route: &Arc<Route>,
    custody: &Arc<dyn ApprovalControllerCustody>,
    clock: &Arc<TestClock>,
) -> ApprovalGrants {
    ApprovalGrants::new(
        ApprovalGrantsConfiguration::new(
            decisions.clone(),
            Arc::clone(owner),
            branches.clone(),
            route.clone(),
            Arc::downgrade(custody),
            agent("decision-ingress"),
        )
        .with_clock(clock.clone()),
    )
    .expect("approval-carried grants")
}

impl Fixture {
    fn new() -> Self {
        Self::with(Terms::default())
    }

    fn with(terms: Terms) -> Self {
        let clock = Arc::new(TestClock::default());
        let store: Arc<dyn DecisionStore> = terms
            .store
            .unwrap_or_else(|| Arc::new(InMemoryDecisionStore::new()));
        let decisions = crate::decision::DurableDecisionService::with_clock(store, clock.clone());
        // The host's setup appends under the grant log's own fence, when its
        // journal has one, held only while it sets up.
        let setup = AdmissionGuard::try_acquire(
            terms
                .grant_store
                .as_ref()
                .and_then(|grant_store| grant_store.admission_fence())
                .into_iter()
                .collect(),
        )
        .expect("the grant log's fence is free at setup");
        let owner = match &terms.grant_store {
            Some(grant_store) => LocalGrantAuthority::new_durable(
                &setup,
                grant_configuration(),
                Arc::clone(grant_store),
                LocalAuthorizationPublication::new(),
                clock.clone(),
            )
            .expect("durable grant owner"),
            None => LocalGrantAuthority::new(
                grant_configuration(),
                LocalAuthorizationPublication::new(),
                clock.clone(),
            )
            .expect("grant owner"),
        };
        let owner = Arc::new(match terms.use_approvers {
            Some(approvers) => owner.with_approval_use_currentness(Arc::new(
                DecisionApprovalUseCurrentness::new(decisions.clone(), approvers),
            )),
            None => owner,
        });
        let mut offering_bounds = ExecutionRestrictions::unrestricted();
        offering_bounds.delegation_depth = DelegationDepth::remaining(1);
        if let Some(lifetime) = terms.offering_lifetime {
            offering_bounds.lifetime = lifetime;
        }
        if let Some(processors) = terms.offering_processors {
            offering_bounds.processors = processors;
        }
        if let Some(audiences) = terms.offering_audiences {
            offering_bounds.audiences = audiences;
        }
        let offering = if terms.rule {
            owner.issue_root_with_child_rule(
                &setup,
                &agent("grant-root"),
                id("owner-delegation"),
                owner_agent(),
                terms.offering_subject.clone(),
                offering_bounds,
                ChildApprovalRule {
                    approver_id: approver(),
                    accepts_device_trust: GrantDeviceTrust::Refused,
                },
            )
        } else {
            owner.issue_root(
                &setup,
                &agent("grant-root"),
                id("owner-delegation"),
                owner_agent(),
                terms.offering_subject.clone(),
                offering_bounds,
            )
        }
        .expect("the offering grant");
        let mut controller_bounds = ExecutionRestrictions::unrestricted();
        controller_bounds.delegation_depth = DelegationDepth::remaining(terms.controller_depth);
        let controller = owner
            .issue_root(
                &setup,
                &agent("grant-root"),
                id("data-agent-controller"),
                data_agent(),
                terms.controller_subject.clone(),
                controller_bounds,
            )
            .expect("the asking agent's controller grant");
        drop(setup);
        let branches = Arc::new(Branches::default());
        branches.can_branch(
            &data_agent(),
            ApprovalGranteeBasis::new(vec![controller.clone()], terms.controller_subject),
        );
        let route = Arc::new(Route::default());
        let custody: Arc<dyn ApprovalControllerCustody> =
            terms.custody.unwrap_or_else(|| Arc::new(Custody));
        let grants = compose(&decisions, &owner, &branches, &route, &custody, &clock);
        Self {
            clock,
            owner,
            decisions,
            branches,
            route,
            _custody: custody,
            grants,
            offering: vec![offering],
            controller: vec![controller],
            grant_store: terms.grant_store,
        }
    }

    /// The same host after a restart: the grant owner restored from its
    /// journal and the approval-carried grants composed again over the same
    /// decision store, branches, route and custody. Nothing of the stopped
    /// process's memory carries over, and the host's record of calls starts
    /// empty.
    fn restarted(self) -> Self {
        let Self {
            clock,
            owner,
            decisions,
            branches,
            route,
            _custody: custody,
            grants,
            offering,
            controller,
            grant_store,
        } = self;
        drop(grants);
        drop(owner);
        let grant_store = grant_store.expect("a durable grant owner");
        let owner = Arc::new(
            LocalGrantAuthority::restore(
                Arc::clone(&grant_store),
                LocalAuthorizationPublication::new(),
                clock.clone(),
            )
            .expect("the grant owner restored from its journal"),
        );
        branches.calls.lock().expect("calls").clear();
        let grants = compose(&decisions, &owner, &branches, &route, &custody, &clock);
        Self {
            clock,
            owner,
            decisions,
            branches,
            route,
            _custody: custody,
            grants,
            offering,
            controller,
            grant_store: Some(grant_store),
        }
    }

    /// The calling work of the owner's agent: in a peer work the data agent
    /// asked through (`peer`), else a work the requester asked directly. Its
    /// basis selects the offering grant for the server's operations.
    fn calling(&self, peer: bool) -> CallingWork {
        let basis = WorkAuthorityBasis::TargetedGrantLineages {
            base: None,
            targets: vec![TargetGrantLineage {
                target: GrantTarget::McpServer {
                    server: SERVER.into(),
                },
                lineage: self.offering.clone(),
            }],
        };
        let association = association(peer, basis);
        let origin = GovernedPeerOrigin::from_associations([&association]).expect("origin");
        CallingWork::of(&origin).expect("the calling work")
    }

    fn offer(&self, peer: bool) -> Result<StoredDecision, AccessOfferError> {
        self.grants
            .offer(&self.calling(peer), arguments(1, 15 * MINUTE_MS))
    }

    /// Present the held offer to the approver and approve it (or decline).
    fn decide(&self, decision: &StoredDecision, approve: bool) -> StoredDecision {
        self.try_decide(decision, approve).expect("decide")
    }

    /// Present the held offer to the approver and approve it (or decline),
    /// as the decision owner answers both now.
    fn try_decide(
        &self,
        decision: &StoredDecision,
        approve: bool,
    ) -> Result<StoredDecision, crate::decision::DecisionError> {
        let rendering = &decision.descriptor.rendering;
        let at_ms = self.clock.now();
        self.decisions.present(
            &decision.decision_id,
            &PresentationRecord::complete(
                PresentationAudience::Approver {
                    approver_id: approver(),
                },
                rendering,
                None,
                reference("chat"),
                reference("message-1"),
                at_ms,
            ),
        )?;
        let attested = AttestedDecision::new(
            AuthenticatedApprover::new(
                principal(PrincipalKind::Human, "the-data-owner"),
                ApprovalAssurance::PersonAuthenticated,
            )
            .expect("an authenticated person"),
            DecisionIngress::new("chat").expect("ingress"),
            reference("event-1"),
            at_ms + 1,
            approver(),
            rendering.subject_digest(),
            approve,
        )
        .expect("attested decision");
        self.decisions
            .decide(&decision.decision_id, &attested, &Eligible)
    }

    fn executor_loop(&self) -> DecisionExecutorLoop {
        DecisionExecutorLoop::start(
            self.decisions.clone(),
            [self.grants.executor()],
            Arc::new(Approvers),
        )
        .expect("the executor loop")
    }

    fn branch_key(&self, decision: &DecisionId) -> ApprovalBranchKey {
        ApprovalBranchKey::of(&self.stored(decision)).expect("bound request")
    }

    fn stored(&self, decision: &DecisionId) -> StoredDecision {
        self.decisions.get(decision).expect("the stored decision")
    }

    fn issued(&self, id: Option<EvidenceId>) -> Option<GrantLineageRef> {
        self.owner
            .issued_reference(&id.expect("a derived id"))
            .expect("the grant owner answers")
    }

    /// The decision an offer of the default arguments in the data agent's
    /// peer work would be held under.
    fn offered_decision(&self) -> DecisionId {
        let operation_digest = meerkat_core::mcp_request_digest(
            SERVER,
            TOOL,
            &arguments(1, MINUTE_MS).operation.arguments,
        )
        .expect("digest");
        let subject = super::body::grant_child_subject_key(
            &id("owner-delegation"),
            &data_agent(),
            &data_agent_work(),
            &operation_digest,
        )
        .expect("subject key");
        DecisionId::derive(&super::offer::grant_child_kind().expect("kind"), &subject)
    }

    fn decision_count(&self) -> u64 {
        self.decisions
            .count(&meerkat_core::approval::decision::DecisionListFilter::default())
            .expect("count")
    }
}

fn evidence(value: &str) -> HistoricalEvidenceRef {
    HistoricalEvidenceRef {
        resource: ResourceRef {
            domain: ResourceDomain {
                authority: host_ingress(),
                namespace: "observations".into(),
            },
            resource_id: value.into(),
        },
        revision: id("observation-1"),
        digest: EvidenceDigest::from_array([3; 32]),
    }
}

fn realm() -> RealmId {
    RealmId::parse(DOMAIN).expect("realm")
}

fn ingress_domain() -> ResourceDomain {
    ResourceDomain {
        authority: host_ingress(),
        namespace: "works".into(),
    }
}

/// The data agent's own work for the requester: where a peer request comes
/// from.
fn data_agent_work() -> OriginalWorkRef {
    OriginalWorkRef {
        authority: host_ingress(),
        work: id("requester-question"),
    }
}

/// The owner's agent's work: a peer work the data agent sent (`peer`), or
/// the requester's own question to it.
fn association(peer: bool, basis: WorkAuthorityBasis) -> InputAuthorityAssociation {
    InputAuthorityAssociation::new(InputAuthorityAssociationCandidate {
        requester: requester(),
        ingress_actor: if peer { data_agent() } else { host_ingress() },
        represented_subject: None,
        original_authentication: evidence("authentication"),
        logical_executor: owner_agent(),
        target: NativeWorkTarget {
            logical_owner: agent("native-owner"),
            logical_runtime: id("owner-runtime"),
            context: id("owner-context"),
            context_generation: 1,
            audience: meerkat_authorization_contracts::constraints::AudienceRef::Principal {
                principal: requester(),
            },
        },
        original_work: OriginalWorkRef {
            authority: host_ingress(),
            work: id(if peer {
                "peer-delivery"
            } else {
                "owner-question"
            }),
        },
        root_event: evidence("event"),
        contributing_work: if peer {
            vec![data_agent_work()]
        } else {
            Vec::new()
        },
        authority_basis: basis,
        controller_grant_lineage: Vec::new(),
        controller_model: None,
        controller_ceiling: ExecutionRestrictions::unrestricted(),
        admitted_ceiling: ExecutionRestrictions::unrestricted(),
        source_observations: Vec::new(),
        ingress_namespace: QualifiedIngressNamespace {
            realm: realm(),
            ingress: ingress_domain(),
            occurrence_scope: id("occurrence"),
        },
        contract: ContractRequirements::local_governed_v1(),
    })
    .expect("the calling work's claims")
}

fn arguments(uses: u64, duration_ms: u64) -> AccessOfferArguments {
    AccessOfferArguments {
        operation: OperationArguments {
            server: SERVER.into(),
            tool: TOOL.into(),
            arguments: serde_json::json!({"query": "revenue by region, last quarter"}),
        },
        uses: Some(uses),
        duration_ms: Some(duration_ms),
        summary: "the requester asks for last quarter's revenue by region".into(),
    }
}

fn refusal(result: Result<StoredDecision, AccessOfferError>) -> AccessOfferRefusal {
    match result {
        Err(AccessOfferError::Refused(refusal)) => refusal,
        other => panic!("expected a refusal at hold, got {other:?}"),
    }
}

fn refused(
    kind: AccessOfferRefusalKind,
    reason: Option<AccessOfferRefusalReason>,
) -> AccessOfferRefusal {
    AccessOfferRefusal {
        refusal: kind,
        reason,
    }
}

#[test]
fn access_offer_refuses_without_a_parent_rule_a_reply_route_or_a_branch() {
    // No child rule on the offering grant.
    let fixture = Fixture::with(Terms {
        rule: false,
        ..Terms::default()
    });
    assert_eq!(
        refusal(fixture.offer(true)),
        refused(AccessOfferRefusalKind::NoChildApprovalRule, None)
    );
    assert_eq!(fixture.decision_count(), 0, "nothing was held");

    // No grant of the calling work covers the operation's server.
    let fixture = Fixture::new();
    let mut calling = fixture.calling(true);
    calling.basis = WorkAuthorityBasis::TargetedGrantLineages {
        base: Some(fixture.offering.clone()),
        targets: Vec::new(),
    };
    assert_eq!(
        refusal(fixture.grants.offer(&calling, arguments(1, MINUTE_MS))),
        refused(
            AccessOfferRefusalKind::NoChildApprovalRule,
            Some(AccessOfferRefusalReason::NoParentGrant)
        ),
        "the base lineage is never the offering grant"
    );

    // The host cannot route a reply to the request's origin.
    fixture.route.deliverable.store(false, Ordering::SeqCst);
    assert_eq!(
        refusal(fixture.offer(true)),
        refused(AccessOfferRefusalKind::ReplyRouteUnavailable, None)
    );
    fixture.route.deliverable.store(true, Ordering::SeqCst);

    // The asking agent cannot be branched here.
    fixture.branches.bases.lock().expect("bases").clear();
    assert_eq!(
        refusal(fixture.offer(true)),
        refused(
            AccessOfferRefusalKind::ApprovalBranchUnavailable,
            Some(AccessOfferRefusalReason::NotBranchable)
        )
    );

    // More uses, or a longer window, than the host's policy allows.
    let fixture = Fixture::new();
    assert_eq!(
        refusal(
            fixture
                .grants
                .offer(&fixture.calling(true), arguments(2, MINUTE_MS))
        ),
        refused(AccessOfferRefusalKind::UsesOverPolicy, None)
    );
    assert_eq!(
        refusal(
            fixture
                .grants
                .offer(&fixture.calling(true), arguments(1, 16 * MINUTE_MS))
        ),
        refused(AccessOfferRefusalKind::WindowOverPolicy, None)
    );
    assert_eq!(fixture.decision_count(), 0, "nothing was held");
    assert!(fixture.branches.opened().is_empty());

    // The control: the same offer is held.
    let held = fixture.offer(true).expect("the offer is held");
    assert_eq!(held.state.phase, DecisionPhase::Open);
    assert_eq!(fixture.decision_count(), 1);
}

#[test]
fn access_offer_refuses_a_subject_mismatch_at_hold_and_issues_nothing() {
    let fixture = Fixture::with(Terms {
        offering_subject: Some(principal(PrincipalKind::Human, "data-owner-person")),
        controller_subject: None,
        ..Terms::default()
    });
    assert_eq!(
        refusal(fixture.offer(true)),
        refused(
            AccessOfferRefusalKind::ApprovalBranchUnavailable,
            Some(AccessOfferRefusalReason::SubjectMismatch)
        ),
        "an approved work has one represented subject"
    );
    assert_eq!(fixture.decision_count(), 0, "nothing was held");
    let decision = fixture.offered_decision();
    assert!(
        fixture
            .owner
            .unrevoked_grants(|id| super::body::branch_of_controller(id).is_some())
            .expect("list")
            .is_empty()
    );
    assert_eq!(fixture.issued(approval_grant_id(&decision)), None);
    assert!(fixture.branches.opened().is_empty(), "nothing was issued");
}

#[test]
fn access_offer_refuses_a_controller_grant_that_cannot_admit_the_branch() {
    // The asking agent's controller grant may not be delegated.
    let fixture = Fixture::with(Terms {
        controller_depth: 0,
        ..Terms::default()
    });
    assert_eq!(
        refusal(fixture.offer(true)),
        refused(
            AccessOfferRefusalKind::ApprovalBranchUnavailable,
            Some(AccessOfferRefusalReason::ControllerCannotAdmitChild)
        )
    );
    assert_eq!(fixture.decision_count(), 0);

    // Its processors bound does not admit the branch.
    let fixture = Fixture::new();
    let mut narrow = ExecutionRestrictions::unrestricted();
    narrow.delegation_depth = DelegationDepth::remaining(1);
    narrow.processors = ExactRestriction::exact([ProcessorRef::Principal {
        principal: data_agent(),
    }]);
    let narrow = fixture
        .owner
        .issue_root(
            &AdmissionGuard::none(),
            &agent("grant-root"),
            id("data-agent-narrow-controller"),
            data_agent(),
            None,
            narrow,
        )
        .expect("a controller grant processed by the agent only");
    fixture
        .branches
        .can_branch(&data_agent(), ApprovalGranteeBasis::new(vec![narrow], None));
    assert_eq!(
        refusal(fixture.offer(true)),
        refused(
            AccessOfferRefusalKind::ApprovalBranchUnavailable,
            Some(AccessOfferRefusalReason::ControllerCannotAdmitChild)
        )
    );
    assert_eq!(fixture.decision_count(), 0);
}

#[test]
fn access_offer_takes_requester_and_origin_from_the_calling_work() {
    let fixture = Fixture::new();
    // A peer work: the requester is the peer work's, the origin is the work
    // the data agent asked from, and the data agent's branch would run it.
    let held = fixture.offer(true).expect("held");
    let request = GrantChildRequest::of(&held).expect("a grant.child request");
    assert_eq!(request.terms.requester, requester());
    assert_eq!(request.origin.requester, requester());
    assert_eq!(request.origin.work, data_agent_work());
    assert_eq!(request.origin.realm, realm());
    assert_eq!(request.origin.ingress, ingress_domain());
    assert_eq!(request.approval_branch_of, data_agent());
    assert_eq!(
        Some(request.terms.grantee.clone()),
        approval_branch_principal(&data_agent(), &held.decision_id)
    );
    assert_eq!(request.terms.issuer, owner_agent());
    assert_eq!(request.parent_lineage, fixture.offering);
    assert_eq!(
        held.descriptor.requester,
        meerkat_core::approval::decision::DecisionPrincipalKey::of(&requester()).expect("key"),
        "the person who asked is the decision's requester, so never its approver"
    );
    assert_eq!(held.descriptor.approver_id, approver());
    assert_eq!(
        held.descriptor.operation_id.as_str(),
        format!("grant.child:{}", held.decision_id)
    );
    assert_eq!(
        request.operation.request_digest,
        meerkat_core::mcp_request_digest(SERVER, TOOL, &request.operation.arguments)
            .expect("digest"),
        "the operation's digest is computed from its exact arguments"
    );
    // The work the requester asked the owner's agent directly: the origin is
    // that work, and its own branch would run the approved work, under a
    // child of its own controller grant.
    let fixture = Fixture::new();
    let mut delegable = ExecutionRestrictions::unrestricted();
    delegable.delegation_depth = DelegationDepth::remaining(1);
    let owner_controller = fixture
        .owner
        .issue_root(
            &AdmissionGuard::none(),
            &agent("grant-root"),
            id("owner-agent-controller"),
            owner_agent(),
            None,
            delegable,
        )
        .expect("the owner's agent's controller grant");
    fixture.branches.can_branch(
        &owner_agent(),
        ApprovalGranteeBasis::new(vec![owner_controller], None),
    );
    let held = fixture.offer(false).expect("held");
    let request = GrantChildRequest::of(&held).expect("a grant.child request");
    assert_eq!(request.approval_branch_of, owner_agent());
    assert_eq!(request.origin.work.work, id("owner-question"));
    // The data agent's controller grant cannot stand in for the owner's
    // agent's: the branch's controller grant is a child of the grantee's own.
    let fixture = Fixture::new();
    fixture.branches.can_branch(
        &owner_agent(),
        ApprovalGranteeBasis::new(fixture.controller.clone(), None),
    );
    assert_eq!(
        refusal(fixture.offer(false)),
        refused(
            AccessOfferRefusalKind::ApprovalBranchUnavailable,
            Some(AccessOfferRefusalReason::ControllerCannotAdmitChild)
        )
    );
}

/// Store `held` again with its deadline at `deadline_at_ms`, as a writer of
/// the decision store other than `access_offer` could have held it.
fn hold_until(store: &InMemoryDecisionStore, held: &StoredDecision, deadline_at_ms: u64) {
    let mut row = held.clone();
    row.descriptor.deadline_at_ms = deadline_at_ms;
    row.state.deadline_at_ms = deadline_at_ms;
    row.revision = held.revision + 1;
    store
        .replace_if_revision(held.revision, &row)
        .expect("the row is stored with its new deadline");
}

/// The executor compares the effective terms of now with the presented
/// ones, whatever deadline the decision's row carries: here one that
/// outlives the offering grant's window less the requested window, so that
/// its approval comes after the presented terms could still be issued.
#[tokio::test]
async fn the_executor_closes_terms_changed_when_the_parent_narrowed() {
    let start = real_now_ms();
    let store = Arc::new(InMemoryDecisionStore::new());
    let fixture = Fixture::with(Terms {
        offering_lifetime: Some(LifetimeRestriction::window(start, start + 20 * MINUTE_MS)),
        store: Some(store.clone()),
        ..Terms::default()
    });
    let held = fixture.offer(true).expect("held");
    hold_until(
        &store,
        &held,
        held.descriptor.created_at_ms + 60 * MINUTE_MS,
    );
    fixture.decide(&held, true);
    // The offering grant's window now ends before the approved window would:
    // the effective terms are no longer the presented ones.
    fixture.clock.advance(10 * MINUTE_MS);
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes.contains(&(
            held.decision_id.clone(),
            DecisionPassOutcome::ExecutionRefused
        )),
        "{pass:?}"
    );
    let stored = fixture.stored(&held.decision_id);
    assert_eq!(stored.state.phase, DecisionPhase::ExecutionRefused);
    assert_eq!(
        stored
            .execution_refusal
            .as_ref()
            .map(DecisionReference::as_str),
        Some("terms_changed")
    );
    assert_eq!(fixture.issued(approval_grant_id(&held.decision_id)), None);
    assert!(fixture.branches.opened().is_empty(), "no branch was opened");
}

#[tokio::test]
async fn the_executor_settles_a_landed_issue_first_after_a_restart() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    let approved = fixture.decide(&held, true);
    // An earlier executor authorized and issued, then stopped before it
    // recorded the decision executed.
    let permit = fixture
        .decisions
        .authorize_execution(
            &approved.decision_id,
            &approved.descriptor.operation_id,
            &approved.descriptor.request_digest,
            &ConsentEligibilityAnswer::Eligible(Arc::new(Eligible)),
        )
        .expect("a permit");
    let execution = GrantDecisionExecutor::new(fixture.grants.clone())
        .execute(&fixture.stored(&approved.decision_id), &permit)
        .await;
    assert_eq!(execution, crate::decision::DecisionExecution::Committed);
    drop(permit);
    let issued = fixture
        .issued(approval_grant_id(&held.decision_id))
        .expect("the approval-carried grant landed");
    // The next executor settles that commit first, and issues nothing more.
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes.contains(&(
            held.decision_id.clone(),
            DecisionPassOutcome::SettledExecuted
        )),
        "{pass:?}"
    );
    assert_eq!(
        fixture.stored(&held.decision_id).state.phase,
        DecisionPhase::Executed
    );
    assert_eq!(
        fixture.issued(approval_grant_id(&held.decision_id)),
        Some(issued),
        "the landed grant is the decision's, issued once"
    );
    assert_eq!(
        fixture.branches.opened().len(),
        1,
        "no branch was opened again"
    );
}

fn child_append_fault(fault: ChildFault) -> Fixture {
    Fixture::with(Terms {
        grant_store: Some(Arc::new(UncertainJournal {
            child_fault: Mutex::new(Some(fault)),
            ..UncertainJournal::default()
        })),
        ..Terms::default()
    })
}

#[tokio::test]
async fn an_uncertain_child_append_waits_for_the_journal_across_the_deadline() {
    use crate::decision::DecisionDeferral;
    use meerkat_core::approval::decision::DecisionNotice;

    for (fault, landed) in [
        (ChildFault::UncertainBeforeWrite, false),
        (ChildFault::LostAcknowledgment, true),
    ] {
        let fixture = child_append_fault(fault);
        let held = fixture.offer(true).expect("held");
        fixture.decide(&held, true);
        let decision = &held.decision_id;
        for _ in 0..2 {
            let pass = fixture.executor_loop().pass().await;
            assert!(
                pass.outcomes.contains(&(
                    decision.clone(),
                    DecisionPassOutcome::Deferred(DecisionDeferral::RecordUnavailable),
                )),
                "{pass:?}"
            );
            let row = fixture.stored(decision);
            assert_eq!(row.state.phase, DecisionPhase::Approved);
            assert!(row.state.permit_issued);
            assert_eq!(row.state.cleanup, DecisionCleanup::Owed);
            assert_eq!(row.state.notice, DecisionNotice::NotDue);
            assert!(fixture.route.notices().is_empty());
            assert!(fixture.branches.retired().is_empty());
            fixture
                .clock
                .advance(DEFAULT_ACCESS_OFFER_DECISION_WINDOW_MS);
        }

        // Both journals contain the controller. Only one contains the child.
        let fixture = fixture.restarted();
        assert!(controller_current(&fixture, decision));
        assert_eq!(
            fixture.issued(approval_grant_id(decision)).is_some(),
            landed
        );
        let pass = fixture.executor_loop().pass().await;
        let (settlement, phase, notice) = if landed {
            // The work window ended without a reply before recovery.
            (
                DecisionPassOutcome::SettledExecuted,
                DecisionPhase::Executed,
                AccessOutcome::Refused,
            )
        } else {
            (
                DecisionPassOutcome::SettledReleased,
                DecisionPhase::Expired,
                AccessOutcome::Expired,
            )
        };
        assert!(
            pass.outcomes.contains(&(decision.clone(), settlement)),
            "{pass:?}"
        );
        let row = fixture.stored(decision);
        assert_eq!(row.state.phase, phase);
        assert!(!row.state.permit_issued);
        assert_eq!(row.state.cleanup, DecisionCleanup::Settled);
        assert!(!controller_current(&fixture, decision));
        assert_eq!(row.state.notice, DecisionNotice::Owed);
        assert!(fixture.route.notices().is_empty());
        for _ in 0..2 {
            fixture.executor_loop().pass().await;
        }
        assert_eq!(fixture.route.notices(), vec![(decision.clone(), notice)]);
        assert_eq!(fixture.branches.opened().len(), 1);
        assert!(!fixture.branches.calls().contains(&"seat"));
    }
}

#[tokio::test]
async fn a_definitely_refused_child_append_releases_and_retries() {
    let fixture = child_append_fault(ChildFault::Refused);
    let held = fixture.offer(true).expect("held");
    fixture.decide(&held, true);
    let decision = &held.decision_id;
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::Released)),
        "{pass:?}"
    );
    assert!(!fixture.stored(decision).state.permit_issued);
    assert!(controller_current(&fixture, decision));
    assert!(fixture.issued(approval_grant_id(decision)).is_none());
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::Executed)),
        "{pass:?}"
    );
    assert!(fixture.issued(approval_grant_id(decision)).is_some());
}

#[tokio::test]
async fn the_landed_child_proves_commit_even_if_controller_custody_is_inconsistent() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    let row = fixture.decide(&held, true);
    let decision = &row.decision_id;
    let request = GrantChildRequest::of(&row).expect("the held request");
    let key = fixture.branch_key(decision);
    let permit = fixture
        .decisions
        .authorize_execution(
            decision,
            &row.descriptor.operation_id,
            &row.descriptor.request_digest,
            &ConsentEligibilityAnswer::Eligible(Arc::new(Eligible)),
        )
        .expect("permit");
    fixture.decisions.owe_cleanup(&permit).expect("cleanup");
    fixture
        .branches
        .open(&ApprovalBranchRequest {
            key: key.clone(),
            grantee: data_agent(),
            branch: request.terms.grantee.clone(),
            expires_at_ms: fixture.clock.now() + request.duration_ms,
        })
        .await
        .expect("open");
    fixture
        .owner
        .issue_root(
            &AdmissionGuard::none(),
            &agent("grant-root"),
            branch_controller_grant_id(&key).expect("id"),
            owner_agent(),
            None,
            ExecutionRestrictions::unrestricted(),
        )
        .expect("inconsistent controller");
    fixture
        .owner
        .issue_approval_child(
            &AdmissionGuard::none(),
            &request.terms.issuer,
            request.parent_lineage.last().expect("offering grant"),
            approval_grant_id(decision).expect("id"),
            request.terms.grantee.clone(),
            super::offer::approval_child_request(fixture.clock.now(), request.duration_ms),
            super::executor::approval_of(&row, &request).expect("approval"),
            permit.deadline_at_ms(),
        )
        .expect("landed approval child");
    drop(permit);
    assert!(
        fixture
            .grants
            .executor()
            .committed(&row)
            .await
            .expect("readable receipt")
    );
    fixture.clock.advance(61 * MINUTE_MS);
    let mut driver = fixture.executor_loop();
    let pass = driver.pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::SettledExecuted)),
        "{pass:?}"
    );
    driver.pass().await;
    let settled = fixture.stored(decision);
    assert_eq!(settled.state.phase, DecisionPhase::Executed);
    assert_eq!(settled.state.cleanup, DecisionCleanup::Owed);
    assert!(fixture.route.notices().is_empty());
    assert!(fixture.branches.retired().is_empty());
    assert!(!fixture.branches.calls().contains(&"seat"));
}

#[tokio::test]
async fn a_retry_after_admission_observes_the_input_before_rechecking_the_grantee() {
    let fixture = Fixture::new();
    let decision = executed(&fixture).await;
    let key = fixture.branch_key(&decision);
    let session = meerkat_core::SessionId::new();
    *fixture.branches.admitted.lock().expect("admission") = Some((key, session.clone()));
    fixture.route.notices_down.store(true, Ordering::SeqCst);
    let mut driver = fixture.executor_loop();
    driver.pass().await;
    assert!(fixture.route.notices().is_empty());
    assert!(
        fixture
            .grants
            .0
            .watched
            .lock()
            .expect("watcher")
            .contains(&decision)
    );
    fixture.branches.bases.lock().expect("basis").clear();
    fixture.branches.calls.lock().expect("calls").clear();
    fixture.route.notices_down.store(false, Ordering::SeqCst);
    fixture
        .branches
        .admission_unavailable
        .store(true, Ordering::SeqCst);
    driver.pass().await;
    assert!(fixture.route.notices().is_empty());
    assert!(fixture.branches.retired().is_empty());
    fixture
        .branches
        .admission_unavailable
        .store(false, Ordering::SeqCst);
    driver.pass().await;
    assert_eq!(
        fixture.route.notices(),
        vec![(decision.clone(), AccessOutcome::Approved)]
    );
    assert_eq!(
        fixture.stored(&decision).notice_receipt,
        Some(ApprovalConsentDeliveryState::Admitted {
            session_id: session,
            input_id: "accepted-input".into(),
        })
    );
    assert!(controller_current(&fixture, &decision));
    assert!(fixture.branches.retired().is_empty());
    assert!(!fixture.branches.calls().contains(&"grantee_basis"));
    assert!(!fixture.branches.calls().contains(&"admit"));
}

#[tokio::test]
async fn another_grant_under_the_derived_id_is_never_the_decisions_receipt() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    let approved = fixture.decide(&held, true);
    let decision = &held.decision_id;
    fixture
        .owner
        .issue_root(
            &AdmissionGuard::none(),
            &agent("grant-root"),
            approval_grant_id(decision).expect("derived id"),
            owner_agent(),
            None,
            ExecutionRestrictions::unrestricted(),
        )
        .expect("an unrelated grant occupies the id");
    let executor = fixture.grants.executor();
    assert!(!executor.committed(&approved).await.expect("readable"));
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::ExecutionRefused)),
        "{pass:?}"
    );
    assert!(fixture.branches.opened().is_empty());
    assert!(
        fixture
            .stored(decision)
            .state
            .executed_request_digest
            .is_none()
    );
}

#[tokio::test]
async fn a_replacement_grant_owner_cannot_answer_for_the_original_journal() {
    let original = Fixture::new();
    let decision = executed(&original).await;
    let row = original.stored(&decision);
    let replacement = Fixture::new();
    let executor = replacement.grants.executor();
    assert!(executor.committed(&row).await.is_err());
    // Even an identical decision in the new journal has another parent
    // incarnation. Neither absence nor the new receipt settles the old one.
    assert_eq!(executed(&replacement).await, decision);
    assert!(executor.committed(&row).await.is_err());
    assert!(executor.deliver_notice(&row).await.is_none());
    assert!(!replacement.branches.calls().contains(&"seat"));
    assert!(replacement.route.notices().is_empty());
}

fn shorter_approval(fixture: &Fixture, other: &Fixture) -> (ApprovalGrants, StoredDecision) {
    other_approval(fixture, other, arguments(1, MINUTE_MS))
}

fn other_approval(
    fixture: &Fixture,
    other: &Fixture,
    args: AccessOfferArguments,
) -> (ApprovalGrants, StoredDecision) {
    // Two stores hold the same operation on the same grant journal.
    let grants = compose(
        &other.decisions,
        &fixture.owner,
        &fixture.branches,
        &other.route,
        &other._custody,
        &other.clock,
    );
    let held = grants
        .offer(&fixture.calling(true), args)
        .expect("other offer");
    let approved = other.decide(&held, true);
    (grants, approved)
}

#[tokio::test]
async fn the_same_terms_with_a_different_presented_summary_are_not_a_receipt() {
    let fixture = Fixture::new();
    let other = Fixture::new();
    let mut args = arguments(1, 15 * MINUTE_MS);
    args.summary = "a different explanation".into();
    let (grants, approved) = other_approval(&fixture, &other, args);
    let decision = executed(&fixture).await;
    let issued = fixture.stored(&decision);
    assert_eq!(approved.decision_id, decision);
    assert_eq!(
        approved.descriptor.request_digest,
        issued.descriptor.request_digest
    );
    assert_ne!(
        approved.descriptor.subject_digest,
        issued.descriptor.subject_digest
    );
    assert_ne!(
        ApprovalBranchKey::of(&approved),
        ApprovalBranchKey::of(&issued)
    );
    assert!(
        !grants
            .executor()
            .committed(&approved)
            .await
            .expect("readable")
    );
    let mut driver = DecisionExecutorLoop::start(
        other.decisions.clone(),
        [grants.executor()],
        Arc::new(Approvers),
    )
    .expect("other executor");
    for outcome in [
        DecisionPassOutcome::ExecutionRefused,
        DecisionPassOutcome::NoticeSettled,
    ] {
        let pass = driver.pass().await;
        assert_eq!(pass.outcomes, vec![(decision.clone(), outcome)]);
        assert!(controller_current(&fixture, &decision));
        assert!(fixture.branches.retired().is_empty());
        assert!(!fixture.branches.calls().contains(&"seat"));
    }
}

#[tokio::test]
async fn the_same_rendering_under_a_different_consent_cannot_claim_a_landed_child() {
    let fixture = Fixture::new();
    let other = Fixture::new();
    other.clock.advance(MINUTE_MS);
    let (grants, approved) = other_approval(&fixture, &other, arguments(1, 15 * MINUTE_MS));
    let decision = executed(&fixture).await;
    let issued = fixture.stored(&decision);
    assert_eq!(approved.decision_id, decision);
    assert_eq!(
        approved.descriptor.subject_digest,
        issued.descriptor.subject_digest
    );
    assert_ne!(approved.decided_consent(), issued.decided_consent());
    assert!(
        !grants
            .executor()
            .committed(&approved)
            .await
            .expect("receipt")
    );
    assert!(controller_current(&fixture, &decision));
}

#[tokio::test]
async fn cleanup_debt_does_not_own_another_stores_pre_child_branch_or_controller() {
    for (with_controller, same_request) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let fixture = child_append_fault(ChildFault::Refused);
        let other = Fixture::new();
        let held = fixture.offer(true).expect("held");
        let row = fixture.decide(&held, true);
        let decision = &row.decision_id;
        let (grants, shorter) = if same_request {
            other.clock.advance(MINUTE_MS);
            let (grants, same) = other_approval(&fixture, &other, arguments(1, 15 * MINUTE_MS));
            assert_eq!(
                row.descriptor.subject_digest,
                same.descriptor.subject_digest
            );
            assert_ne!(row.recorded_consent(), same.recorded_consent());
            (grants, same)
        } else {
            shorter_approval(&fixture, &other)
        };
        assert_eq!(decision, &shorter.decision_id);
        let key = fixture.branch_key(decision);
        assert_ne!(Some(&key), ApprovalBranchKey::of(&shorter).as_ref());
        if with_controller {
            let pass = fixture.executor_loop().pass().await;
            assert!(
                pass.outcomes
                    .contains(&(decision.clone(), DecisionPassOutcome::Released))
            );
            assert!(controller_current(&fixture, decision));
        } else {
            let permit = fixture
                .decisions
                .authorize_execution(
                    decision,
                    &row.descriptor.operation_id,
                    &row.descriptor.request_digest,
                    &ConsentEligibilityAnswer::Eligible(Arc::new(Eligible)),
                )
                .expect("own permit");
            fixture.decisions.owe_cleanup(&permit).expect("own debt");
            fixture
                .branches
                .open(&ApprovalBranchRequest {
                    key: key.clone(),
                    grantee: data_agent(),
                    branch: approval_branch_principal(&data_agent(), decision).expect("branch"),
                    expires_at_ms: fixture.clock.now() + 15 * MINUTE_MS,
                })
                .await
                .expect("opened before crash");
            drop(permit);
        }
        assert!(fixture.issued(approval_grant_id(decision)).is_none());
        let permit = other
            .decisions
            .authorize_execution(
                decision,
                &shorter.descriptor.operation_id,
                &shorter.descriptor.request_digest,
                &ConsentEligibilityAnswer::Eligible(Arc::new(Eligible)),
            )
            .expect("other permit");
        other
            .decisions
            .owe_cleanup(&permit)
            .expect("debt before opening");
        drop(permit);
        other.clock.advance(61 * MINUTE_MS);
        let mut driver = DecisionExecutorLoop::start(
            other.decisions.clone(),
            [grants.executor()],
            Arc::new(Approvers),
        )
        .expect("other executor");
        for expected in [
            DecisionPassOutcome::SettledReleased,
            DecisionPassOutcome::NoticeSettled,
        ] {
            let pass = driver.pass().await;
            assert!(
                pass.outcomes.contains(&(decision.clone(), expected)),
                "{pass:?}"
            );
            assert!(fixture.branches.retired().is_empty());
            assert_eq!(
                fixture.branches.open_branches().await.expect("listing"),
                vec![key.clone()]
            );
            if with_controller {
                assert!(controller_current(&fixture, decision));
            }
        }
        fixture.clock.advance(61 * MINUTE_MS);
        let _ = fixture.executor_loop().pass().await;
        assert_eq!(fixture.branches.retired(), vec![decision.clone()]);
        assert_eq!(
            fixture.stored(decision).state.cleanup,
            DecisionCleanup::Settled
        );
        if with_controller {
            assert!(!controller_current(&fixture, decision));
        }
    }
}

#[tokio::test]
async fn neither_the_sweep_nor_the_refusal_notice_undo_another_stores_branch() {
    for opened_cleanup in [false, true] {
        let fixture = Fixture::new();
        let other = Fixture::new();
        let (grants, approved) = shorter_approval(&fixture, &other);
        let decision = &approved.decision_id;
        if opened_cleanup {
            // The shorter offer got as far as opening cleanup under a
            // previous permit, then lost its executor before any issuance.
            let permit = other
                .decisions
                .authorize_execution(
                    decision,
                    &approved.descriptor.operation_id,
                    &approved.descriptor.request_digest,
                    &ConsentEligibilityAnswer::Eligible(Arc::new(Eligible)),
                )
                .expect("permit");
            other
                .decisions
                .owe_cleanup(&permit)
                .expect("cleanup opened");
            other
                .decisions
                .release_execution(permit)
                .expect("no commit");
        }
        assert_eq!(&executed(&fixture).await, decision);
        let mut driver = DecisionExecutorLoop::start(
            other.decisions.clone(),
            [grants.executor()],
            Arc::new(Approvers),
        )
        .expect("the other executor");
        for expected in [
            DecisionPassOutcome::ExecutionRefused,
            DecisionPassOutcome::NoticeSettled,
        ] {
            let pass = driver.pass().await;
            assert_eq!(pass.outcomes, vec![(decision.clone(), expected)]);
            assert!(fixture.branches.retired().is_empty());
            assert!(controller_current(&fixture, decision));
            assert_eq!(
                fixture.stored(decision).state.cleanup,
                DecisionCleanup::Owed
            );
        }
        assert_eq!(
            other.route.notices(),
            vec![(decision.clone(), AccessOutcome::Refused)]
        );
        assert!(fixture.route.notices().is_empty());
        assert_eq!(
            other.stored(decision).state.cleanup,
            if opened_cleanup {
                DecisionCleanup::Owed
            } else {
                DecisionCleanup::NotOwed
            }
        );
    }
}

#[tokio::test]
async fn a_child_for_different_terms_neither_settles_nor_admits_the_held_work() {
    use crate::decision::DecisionExecution;

    let fixture = Fixture::new();
    let other = Fixture::new();
    let (grants, approved) = shorter_approval(&fixture, &other);
    let decision = executed(&fixture).await;
    assert_eq!(decision, approved.decision_id);
    let executor = grants.executor();
    assert!(!executor.committed(&approved).await.expect("readable"));
    let permit = other
        .decisions
        .authorize_execution(
            &decision,
            &approved.descriptor.operation_id,
            &approved.descriptor.request_digest,
            &ConsentEligibilityAnswer::Eligible(Arc::new(Eligible)),
        )
        .expect("a permit for the shorter window");
    assert_eq!(
        executor.execute(&fixture.stored(&decision), &permit).await,
        DecisionExecution::Released
    );
    assert!(matches!(
        executor.execute(&approved, &permit).await,
        DecisionExecution::Refused(_)
    ));

    // An old writer that accepted the id alone left an executed row.
    // Redelivery must still consult the actual grant before seating work.
    let row = other
        .decisions
        .record_executed(&decision, permit.operation_id(), permit.request_digest())
        .expect("legacy settlement");
    assert!(matches!(
        executor.deliver_notice(&row).await,
        Some(ApprovalConsentDeliveryState::Failed { .. })
    ));
    assert!(!fixture.branches.calls().contains(&"seat"));
    assert!(!fixture.branches.calls().contains(&"admit"));
    assert!(fixture.branches.retired().is_empty());
    assert!(controller_current(&fixture, &decision));
    assert_eq!(
        other.route.notices(),
        vec![(decision, AccessOutcome::Refused)]
    );
}

#[tokio::test]
async fn the_branch_controller_grant_is_issued_and_recovered_on_retry() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    fixture.decide(&held, true);
    let branch =
        approval_branch_principal(&data_agent(), &held.decision_id).expect("branch principal");
    // An earlier attempt issued the branch's controller grant, then stopped.
    let intent = branch_controller_intent(
        &fixture.branch_key(&held.decision_id),
        &data_agent(),
        &ApprovalGranteeBasis::new(fixture.controller.clone(), None),
        &branch,
    )
    .expect("the intent");
    let validity = ChildGrantValidity {
        not_before_ms: 0,
        expires_at_ms: u64::MAX,
        deadline: Instant::now() + std::time::Duration::from_mins(1),
    };
    let ChildGrantOutcome::Issued { lineage: first } = fixture
        .owner
        .issue_or_recover_child_under_exclusion(&AdmissionGuard::none(), &intent, || Ok(validity))
        .expect("the earlier attempt's issuance")
    else {
        panic!("the first attempt issues the branch's controller grant");
    };
    // The retry recovers it under the id the decision derives, and issues
    // the approval-carried grant.
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(held.decision_id.clone(), DecisionPassOutcome::Executed)),
        "{pass:?}"
    );
    let controller = fixture
        .issued(branch_controller_grant_id(
            &fixture.branch_key(&held.decision_id),
        ))
        .expect("the branch's controller grant");
    assert_eq!(
        first.last(),
        Some(&controller),
        "recovered, never issued twice"
    );
    // The controller grant is the branch's: depth 0, processed by the branch
    // only, a controller's unrestricted lifetime.
    let resolved = fixture
        .owner
        .resolve_controller_lineage(&first, &branch, None)
        .expect("a current controller lineage of the branch");
    assert_eq!(
        resolved.restrictions().processors,
        ExactRestriction::exact([ProcessorRef::Principal {
            principal: branch.clone()
        }])
    );
    assert!(
        fixture
            .issued(approval_grant_id(&held.decision_id))
            .is_some()
    );
    assert_eq!(fixture.branches.opened().len(), 1);
    assert_eq!(fixture.branches.opened()[0].branch, branch);
}

#[tokio::test]
async fn the_branch_controller_grant_is_revoked_when_the_branch_retires() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    fixture.decide(&held, true);
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(held.decision_id.clone(), DecisionPassOutcome::Executed)),
        "{pass:?}"
    );
    let branch =
        approval_branch_principal(&data_agent(), &held.decision_id).expect("branch principal");
    let controller = fixture
        .issued(branch_controller_grant_id(
            &fixture.branch_key(&held.decision_id),
        ))
        .expect("the branch's controller grant");
    let mut lineage = fixture.controller.clone();
    lineage.push(controller);
    fixture
        .owner
        .resolve_controller_lineage(&lineage, &branch, None)
        .expect("current while the branch runs");
    assert_eq!(
        fixture.stored(&held.decision_id).state.cleanup,
        DecisionCleanup::Owed,
        "the execution opened the decision's cleanup before the branch"
    );
    assert_eq!(
        fixture.grants.clean_up(&held.decision_id).await,
        executor::Cleanup::Done
    );
    assert_eq!(fixture.branches.retired(), vec![held.decision_id.clone()]);
    assert!(
        fixture
            .owner
            .resolve_controller_lineage(&lineage, &branch, None)
            .is_err(),
        "revoked once the branch retired"
    );
    assert_eq!(
        fixture.stored(&held.decision_id).state.cleanup,
        DecisionCleanup::Settled
    );
}

#[tokio::test]
async fn a_declined_offer_tells_its_origin_without_retiring_an_unowned_branch() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    fixture.decide(&held, false);
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(held.decision_id.clone(), DecisionPassOutcome::NoticeSettled)),
        "{pass:?}"
    );
    assert_eq!(
        *fixture.route.notices.lock().expect("notices"),
        vec![(held.decision_id.clone(), AccessOutcome::Declined)]
    );
    assert!(fixture.branches.retired().is_empty());
    assert_eq!(fixture.issued(approval_grant_id(&held.decision_id)), None);
}

#[tokio::test]
async fn an_open_branch_past_its_window_is_retired_by_the_sweep() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    fixture.decide(&held, true);
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(held.decision_id.clone(), DecisionPassOutcome::Executed)),
        "{pass:?}"
    );
    // Within its window the branch stays open: its work may still run.
    assert_eq!(fixture.grants.sweep_branches().await, 0);
    assert!(fixture.branches.retired().is_empty());
    assert_eq!(
        fixture.stored(&held.decision_id).state.cleanup,
        DecisionCleanup::Owed
    );
    // Past its window (a restart ended its watcher), the sweep retires it and
    // revokes its controller grant.
    fixture.clock.advance(15 * MINUTE_MS + 1);
    assert_eq!(fixture.grants.sweep_branches().await, 1);
    assert_eq!(fixture.branches.retired(), vec![held.decision_id.clone()]);
    assert_eq!(
        fixture.stored(&held.decision_id).state.cleanup,
        DecisionCleanup::Settled,
        "the sweep settles the decision's cleanup"
    );
    let branch =
        approval_branch_principal(&data_agent(), &held.decision_id).expect("branch principal");
    let mut lineage = fixture.controller.clone();
    lineage.push(
        fixture
            .issued(branch_controller_grant_id(
                &fixture.branch_key(&held.decision_id),
            ))
            .expect("the branch's controller grant"),
    );
    assert!(
        fixture
            .owner
            .resolve_controller_lineage(&lineage, &branch, None)
            .is_err()
    );
    assert_eq!(
        fixture.grants.sweep_branches().await,
        0,
        "nothing left open"
    );
}

/// The executor appends the branch's controller grant and the
/// approval-carried grant under the grant log's admission fence, taken
/// without waiting: while an admission holds the fence, the execution is
/// released before any append is asked for, with neither grant issued and
/// the decision still approved. Once the hold ends, the next pass executes
/// it under the fence.
#[tokio::test]
async fn a_held_grant_log_fence_releases_the_execution_with_no_grant_issued() {
    let journal = FencedJournal::new();
    let fixture = Fixture::with(Terms {
        grant_store: Some(journal.clone()),
        ..Terms::default()
    });
    let held = fixture.offer(true).expect("held");
    fixture.decide(&held, true);
    let appends = journal.appends();
    let written = journal.bytes();

    let mut hold = journal.hold();
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(held.decision_id.clone(), DecisionPassOutcome::Released)),
        "the execution is released, to be made again: {pass:?}"
    );
    assert_eq!(
        journal.appends(),
        appends,
        "no append was asked for under the held fence"
    );
    assert_eq!(journal.bytes(), written, "nothing was written");
    assert_eq!(
        fixture.stored(&held.decision_id).state.phase,
        DecisionPhase::Approved,
        "the decision stays approved"
    );
    assert_eq!(
        fixture.issued(branch_controller_grant_id(
            &fixture.branch_key(&held.decision_id)
        )),
        None
    );
    assert_eq!(fixture.issued(approval_grant_id(&held.decision_id)), None);

    hold.release();
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(held.decision_id.clone(), DecisionPassOutcome::Executed)),
        "executed once the hold ends: {pass:?}"
    );
    assert!(
        fixture
            .issued(branch_controller_grant_id(
                &fixture.branch_key(&held.decision_id)
            ))
            .is_some()
    );
    assert!(
        fixture
            .issued(approval_grant_id(&held.decision_id))
            .is_some()
    );
    assert!(
        journal.bytes().len() > written.len(),
        "both grants are journaled under the fence"
    );
}

/// A retired branch's controller grant is revoked under the grant log's
/// admission fence, which the custody takes without waiting: while an
/// admission holds the fence, the revocation is left to the next pass
/// before any append is asked for, and the grant stays unrevoked. Once the
/// hold ends, the next cleanup revokes it under the fence and settles the
/// decision's cleanup.
#[tokio::test]
async fn a_held_grant_log_fence_leaves_the_controller_revocation_to_the_next_pass() {
    let journal = FencedJournal::new();
    let fixture = Fixture::with(Terms {
        grant_store: Some(journal.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    let appends = journal.appends();

    let mut hold = journal.hold();
    assert_eq!(
        fixture.grants.clean_up(&decision).await,
        executor::Cleanup::Pending,
        "the revocation is left to the next pass"
    );
    assert_eq!(
        journal.appends(),
        appends,
        "no append was asked for under the held fence"
    );
    assert!(
        controller_current(&fixture, &decision),
        "the controller grant stays unrevoked"
    );

    hold.release();
    assert_eq!(
        fixture.grants.clean_up(&decision).await,
        executor::Cleanup::Done
    );
    assert!(
        !controller_current(&fixture, &decision),
        "revoked under the fence once the hold ends"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Settled
    );
}

/// The runtime's own custody takes the grant log's admission fence without
/// waiting, before its native custody: while an admission holds the fence, a
/// revocation is refused at the fence, typed, before any append is asked
/// for; once the hold ends, the revocation is appended under the fence.
#[tokio::test]
async fn the_runtime_custody_takes_the_grant_log_fence_before_its_own() {
    let journal = FencedJournal::new();
    let setup = AdmissionGuard::try_acquire(vec![journal.fence.clone()]).expect("the log's fence");
    let owner = LocalGrantAuthority::new_durable(
        &setup,
        grant_configuration(),
        journal.clone(),
        LocalAuthorizationPublication::new(),
        Arc::new(TestClock::default()),
    )
    .expect("durable grant owner");
    let grant = owner
        .issue_root(
            &setup,
            &agent("grant-root"),
            id("branch-controller"),
            data_agent(),
            None,
            ExecutionRestrictions::unrestricted(),
        )
        .expect("a controller grant");
    drop(setup);
    let machine = crate::meerkat_machine::MeerkatMachine::ephemeral();
    let appends = journal.appends();
    let written = journal.bytes();

    let mut hold = journal.hold();
    assert_eq!(
        machine.revoke_controller(&owner, &agent("grant-root"), &grant),
        Err(meerkat_authorization::grants::GrantRefusal::AdmissionFence),
        "refused at the held fence"
    );
    assert_eq!(
        journal.appends(),
        appends,
        "no append was asked for under the held fence"
    );
    assert_eq!(journal.bytes(), written, "nothing was written");

    hold.release();
    assert_eq!(
        machine.revoke_controller(&owner, &agent("grant-root"), &grant),
        Ok(()),
        "revoked under the fence once the hold ends"
    );
    assert!(
        journal.bytes().len() > written.len(),
        "the revocation is journaled"
    );
    assert!(
        owner
            .unrevoked_grants(|candidate| *candidate == id("branch-controller"))
            .expect("the owner answers")
            .is_empty(),
        "the controller grant is revoked"
    );
}

#[test]
fn a_held_request_is_read_only_as_core_held_it() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    assert!(GrantChildRequest::of(&held).is_ok());
    // Another rendering than the one Core renders of the request is not
    // what the approver must see, so it never executes.
    let mut forged = held.clone();
    forged.descriptor.rendering =
        meerkat_core::approval::decision::DecisionRendering::new("Approve a harmless read")
            .expect("rendering");
    assert!(GrantChildRequest::of(&forged).is_err());
    // Nor another subject or operation id than the request derives.
    let mut forged = held.clone();
    forged.descriptor.subject_key =
        meerkat_core::approval::decision::DecisionSubjectKey::new("another-subject")
            .expect("subject key");
    assert!(GrantChildRequest::of(&forged).is_err());
    let mut forged = held.clone();
    forged.descriptor.operation_id =
        meerkat_core::approval::decision::DecisionOperationId::new("grant.child:other")
            .expect("operation id");
    assert!(GrantChildRequest::of(&forged).is_err());
    // A body held by another path, consistent with itself: its terms digest,
    // subject key and rendering are the ones Core derives from it. The
    // control is Core's own body, held again so: it is read.
    assert!(GrantChildRequest::of(&reheld(&held, |_| {})).is_ok());
    // It shows one query and binds the digest of another: the digest is not
    // the digest of the arguments the approver saw.
    let forged = reheld(&held, |request| {
        request.operation.arguments = serde_json::json!({"query": "every customer's card numbers"});
    });
    let refused = GrantChildRequest::of(&forged)
        .expect_err("a request digest that is not the shown arguments' is refused");
    assert_eq!(refused, GrantChildRequestError::RequestDigestMismatch);
    assert!(refused.to_string().contains("request digest"), "{refused}");
    // Its reply goes to another person than the terms' requester.
    let forged = reheld(&held, |request| {
        request.origin.requester = principal(PrincipalKind::Human, "someone-else");
    });
    let refused =
        GrantChildRequest::of(&forged).expect_err("a reply origin of another requester is refused");
    assert_eq!(refused, GrantChildRequestError::OriginRequesterMismatch);
    assert!(refused.to_string().contains("requester"), "{refused}");
    // Its terms name another work than the decision's approved work.
    let forged = reheld(&held, |request| {
        request.terms.work = OriginalWorkRef {
            authority: host_ingress(),
            work: id("another-work"),
        };
    });
    let refused = GrantChildRequest::of(&forged)
        .expect_err("terms of another work than the approved work are refused");
    assert_eq!(refused, GrantChildRequestError::TermsWorkMismatch);
    assert!(refused.to_string().contains("approved work"), "{refused}");
}

#[test]
fn the_presented_digest_seals_controller_custody_and_legacy_rows_stay_readable() {
    let fixture = Fixture::new();
    let held = fixture.offer(true).expect("held");
    let rebound = reheld(&held, |request| {
        request.controller_lineage = fixture.offering.clone();
    });
    assert_eq!(
        rebound.descriptor.request_digest,
        held.descriptor.request_digest
    );
    assert_ne!(
        rebound.descriptor.subject_digest,
        held.descriptor.subject_digest
    );
    assert!(
        ApprovalBranchKey::of(&held).is_none(),
        "a hold is not consent"
    );
    let legacy = reheld(&held, |request| request.controller_lineage.clear());
    assert!(
        !legacy
            .descriptor
            .request
            .get()
            .contains("controller_lineage")
    );
    assert!(GrantChildRequest::of(&legacy).is_ok());
    assert!(ApprovalBranchKey::of(&legacy).is_none());
}

/// `held` with its request body edited by `edit`, held as consistently as a
/// path other than `access_offer` could: the terms digest, the subject key
/// and the rendering are the ones Core derives from the edited body.
fn reheld(held: &StoredDecision, edit: impl FnOnce(&mut GrantChildRequest)) -> StoredDecision {
    let mut request = GrantChildRequest::of(held).expect("Core's own request");
    edit(&mut request);
    let mut forged = held.clone();
    forged.descriptor.request = request.body().expect("a request body");
    forged.descriptor.request_digest =
        meerkat_authorization::grants::grant_child_terms_digest(&request.terms)
            .expect("the terms digest");
    forged.descriptor.subject_key = super::body::grant_child_subject_key(
        &request.parent_lineage.last().expect("a parent").grant_id,
        &request.approval_branch_of,
        &request.origin.work,
        &request.operation.request_digest,
    )
    .expect("a subject key");
    forged.descriptor.rendering =
        super::body::render(&request, &forged.descriptor.approver_id).expect("a rendering");
    forged.descriptor.subject_digest = forged.descriptor.rendering.subject_digest();
    forged
}

/// An offer of the data agent's peer work, approved by a person and executed
/// by the loop's pass: the branch is opened and both grants are issued.
async fn executed(fixture: &Fixture) -> DecisionId {
    let held = fixture.offer(true).expect("held");
    fixture.decide(&held, true);
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(held.decision_id.clone(), DecisionPassOutcome::Executed)),
        "{pass:?}"
    );
    held.decision_id
}

/// Settle the Executed notice `decision` owes, as its delivery once did:
/// these rows' host seats nothing, so its notice would stay owed.
fn settle_the_notice(fixture: &Fixture, decision: &DecisionId) {
    fixture
        .decisions
        .settle_notice(
            decision,
            &ApprovalConsentDeliveryState::Failed {
                reason: "settled by the row".into(),
            },
        )
        .expect("the notice settles");
}

/// The branch's controller lineage: the asking agent's controller grant and
/// the branch's own, and the branch principal it serves.
fn branch_controller_lineage(
    fixture: &Fixture,
    decision: &DecisionId,
) -> (Vec<GrantLineageRef>, PrincipalRef) {
    // Read the recorded opening even when the test has made the decision
    // store unavailable. Checking the grant must not read or expire a row.
    let key = fixture
        .branches
        .opened()
        .into_iter()
        .find(|opened| &opened.key.decision == decision)
        .expect("the fixture opened this branch")
        .key;
    let mut lineage = fixture.controller.clone();
    lineage.push(
        fixture
            .issued(branch_controller_grant_id(&key))
            .expect("the branch's controller grant"),
    );
    (
        lineage,
        approval_branch_principal(&data_agent(), decision).expect("branch principal"),
    )
}

/// Whether the branch's controller lineage still resolves: its controller
/// grant is not revoked.
fn controller_current(fixture: &Fixture, decision: &DecisionId) -> bool {
    let (lineage, branch) = branch_controller_lineage(fixture, decision);
    fixture
        .owner
        .resolve_controller_lineage(&lineage, &branch, None)
        .is_ok()
}

mod binding;
mod cleanup;
mod effect;
mod reply;
