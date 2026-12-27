//! Rows of the responsibility register, on the Memory stores and on the
//! SQLite store.
//!
//! The host's answers come from a fake that keeps its own tables (seats,
//! decision grants, successions and the uses written for them) and COUNTS
//! the grant questions it is
//! asked, so a row can say that a party that is not the decider was refused
//! before the host was asked anything.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use crate::WorkGraphError;
use crate::order::{
    WorkActor, WorkActorSource, WorkCounterpartPartyRef, WorkExchangeId, WorkMemberSeat,
    WorkOrderDesignation, WorkOrderParty,
};
use crate::order_service::WorkOrderHoldAnswer;
use crate::order_store_tests::namespace;
use crate::register::{
    WORK_REGISTER_REFUSAL_CODES, WorkDecisionGrant, WorkDecisionGrantAnswer, WorkDecisionScope,
    WorkDecisionTopic, WorkGrantRef, WorkGrantSource, WorkParticipantRole, WorkProposal,
    WorkProposalId, WorkProposalState, WorkRegisterError, WorkRegisterEvent, WorkRegisterInput,
    WorkRegisterOutcome, WorkRegisterReceipt, WorkRegisterRefusal, WorkRegisterRequest,
    WorkRegisterRole, WorkRegisterSeatAnswer, WorkRegisterStep, WorkResponsibility,
    WorkResponsibilityId, WorkResponsibilityTenure, WorkRuling, WorkRulingException, WorkRulingId,
    WorkRulingState, WorkSuccessionAnswer, WorkSuccessionUseAnswer, WorkSuccessionUseRefusal,
    WorkVerdict,
};
use crate::register_service::{
    WorkRegisterHostAnswer, WorkRegisterHostFacts, WorkRegisterService, taken_on,
};
use crate::register_store::{
    MemoryWorkRegisterStore, WorkRegisterHeldStepOutcome, WorkRegisterStepCommit,
    WorkRegisterStepOutcome, WorkRegisterStore,
};
use crate::types::WorkAdmission;
use crate::types::{
    ClaimWorkItemRequest, CreateWorkItemRequest, LinkWorkItemsRequest, ReleaseWorkItemRequest,
    WorkAdmissionKey, WorkEdgeKind, WorkItem, WorkItemId, WorkNamespace, WorkOwner, WorkOwnerKey,
};
use crate::{MemoryWorkGraphStore, WorkGraphService, WorkGraphStore};

pub(crate) const REALM: &str = "realm-a";
pub(crate) const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";
/// The generation the fake host answers a succession at: it keeps one
/// generation of each.
pub(crate) const SUCCESSION_GENERATION: u64 = 1;

pub(crate) fn seat(generation: u64) -> WorkMemberSeat {
    WorkMemberSeat::new(INCARNATION.parse().unwrap(), generation)
}

pub(crate) fn member(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent("alpha", name).unwrap()
}

pub(crate) fn actor(name: &str, generation: u64) -> WorkActor {
    WorkActor::mob_member(member(name), seat(generation)).unwrap()
}

pub(crate) fn party(name: &str, generation: u64) -> WorkOrderParty {
    WorkOrderParty::mob_member(member(name), seat(generation)).unwrap()
}

pub(crate) fn to(name: &str) -> WorkOrderDesignation {
    WorkOrderDesignation::local(member(name))
}

pub(crate) fn scope(topics: &[&str]) -> WorkDecisionScope {
    WorkDecisionScope::new(
        topics
            .iter()
            .map(|topic| WorkDecisionTopic::new(*topic).unwrap()),
    )
    .unwrap()
}

pub(crate) fn chair_grant() -> WorkDecisionGrant {
    WorkDecisionGrant::new(
        WorkGrantRef::new("grant-release-chair").unwrap(),
        WorkGrantSource::host_declaration("mob-definition/alpha").unwrap(),
    )
}

/// The grant the host answers after it renewed the chair's: another
/// reference and another source than the one the decider was bound on.
fn renewed_grant() -> WorkDecisionGrant {
    WorkDecisionGrant::new(
        WorkGrantRef::new("grant-release-chair-renewed").unwrap(),
        WorkGrantSource::principal(WorkOwnerKey::principal("release-office").unwrap()),
    )
}

pub(crate) fn committed(
    result: Result<WorkRegisterOutcome, WorkRegisterError>,
) -> WorkRegisterReceipt {
    match result {
        Ok(WorkRegisterOutcome::Committed { receipt }) => receipt,
        other => panic!("expected a committed input, got {other:?}"),
    }
}

pub(crate) fn refusal<T: Debug>(result: Result<T, WorkRegisterError>) -> WorkRegisterRefusal {
    match result {
        Err(WorkRegisterError::Refused(refusal)) => refusal,
        other => panic!("expected a typed refusal, got {other:?}"),
    }
}

/// How the fake host answers one use of a succession, in place of what its
/// tables say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextUse {
    /// The use is written and the host cannot say so: the answer of a
    /// write whose end it did not see.
    WrittenAndNotKnown,
    /// Nothing is written and this is the answer.
    Answers(WorkSuccessionUseAnswer),
}

/// The host's own tables, and a count of the grant questions asked.
#[derive(Default)]
pub(crate) struct Host {
    seats: Mutex<BTreeMap<WorkOwnerKey, WorkMemberSeat>>,
    /// A party's grant for a piece of work, with the widest scope it
    /// covers.
    grants: Mutex<
        Vec<(
            WorkOrderParty,
            WorkItemId,
            WorkDecisionScope,
            WorkDecisionGrant,
        )>,
    >,
    /// The successions this host recorded: work, earlier party, later
    /// party.
    successions: Mutex<BTreeSet<(WorkItemId, WorkOrderParty, WorkOrderParty)>>,
    /// The successions of this host whose use is written in its record.
    used: Mutex<BTreeSet<(WorkItemId, WorkOrderParty, WorkOrderParty)>>,
    /// How this host answers the next use of a succession, once, instead
    /// of what its tables say.
    next_use: Mutex<Option<NextUse>>,
    /// A one-shot change after the host reads a succession and before it replies.
    reseat_after_succession: Mutex<Option<(WorkOwnerKey, WorkMemberSeat)>>,
    grant_asked: Mutex<Vec<WorkOrderParty>>,
    /// Every question asked, of any kind, in the order asked.
    asked: Mutex<Vec<&'static str>>,
    /// While set, this host cannot read its own tables: every question is
    /// answered "not known".
    unreadable: Mutex<bool>,
    /// The answers each hold was handed.
    held: Mutex<Vec<Vec<WorkRegisterHostAnswer>>>,
    /// Run once, at the start of the next hold: a change of the host's
    /// own tables after its answers were taken and before the commit.
    before_hold: Mutex<Option<Box<dyn FnOnce(&Host) + Send>>>,
}

impl Host {
    pub(crate) fn seat(&self, name: &str, generation: u64) {
        self.seats
            .lock()
            .unwrap()
            .insert(member(name), seat(generation));
    }

    pub(crate) fn grant(&self, party: WorkOrderParty, work: &WorkItemId, scope: WorkDecisionScope) {
        self.grant_as(party, work, scope, chair_grant());
    }

    /// A grant of this host's with a value of its own.
    pub(crate) fn grant_as(
        &self,
        party: WorkOrderParty,
        work: &WorkItemId,
        scope: WorkDecisionScope,
        grant: WorkDecisionGrant,
    ) {
        self.grants
            .lock()
            .unwrap()
            .push((party, work.clone(), scope, grant));
    }

    pub(crate) fn revoke_grants(&self) {
        self.grants.lock().unwrap().clear();
    }

    /// The host withdraws every succession it recorded, with the mark of
    /// its use: a succession it records afterwards is another row.
    pub(crate) fn withdraw_successions(&self) {
        self.successions.lock().unwrap().clear();
        self.used.lock().unwrap().clear();
    }

    /// Answer the next use of a succession as `next`, once.
    pub(crate) fn next_use(&self, next: NextUse) {
        *self.next_use.lock().unwrap() = Some(next);
    }

    /// Whether the use of that succession is written in this host's
    /// record.
    pub(crate) fn used_now(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> bool {
        self.used
            .lock()
            .unwrap()
            .contains(&(work.clone(), earlier.clone(), later.clone()))
    }

    /// How many uses of a succession were asked of this host.
    pub(crate) fn uses_asked(&self) -> usize {
        self.questions()
            .iter()
            .filter(|what| **what == "use")
            .count()
    }

    pub(crate) fn unseat(&self, name: &str) {
        self.seats.lock().unwrap().remove(&member(name));
    }

    pub(crate) fn set_unreadable(&self, unreadable: bool) {
        *self.unreadable.lock().unwrap() = unreadable;
    }

    /// Record one question; whether this host can read its tables now.
    pub(crate) fn asked(&self, what: &'static str) -> bool {
        self.asked.lock().unwrap().push(what);
        !*self.unreadable.lock().unwrap()
    }

    /// Every question asked so far, of any kind.
    pub(crate) fn asks(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    /// The kind of every question asked so far, in the order asked.
    pub(crate) fn questions(&self) -> Vec<&'static str> {
        self.asked.lock().unwrap().clone()
    }

    /// Forget a change that was set for a hold that did not come.
    pub(crate) fn clear_before_hold(&self) {
        *self.before_hold.lock().unwrap() = None;
    }

    pub(crate) fn succeed(
        &self,
        work: &WorkItemId,
        earlier: WorkOrderParty,
        later: WorkOrderParty,
    ) {
        self.successions
            .lock()
            .unwrap()
            .insert((work.clone(), earlier, later));
    }

    pub(crate) fn before_hold(&self, change: impl FnOnce(&Host) + Send + 'static) {
        *self.before_hold.lock().unwrap() = Some(Box::new(change));
    }

    pub(crate) fn grant_asks(&self) -> usize {
        self.grant_asked.lock().unwrap().len()
    }

    /// How many commits were attempted inside a hold.
    pub(crate) fn holds(&self) -> usize {
        self.held.lock().unwrap().len()
    }

    pub(crate) fn last_held(&self) -> Vec<WorkRegisterHostAnswer> {
        self.held
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn grant_now(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> Option<WorkDecisionGrant> {
        self.grants
            .lock()
            .unwrap()
            .iter()
            .find(|(granted, granted_work, covers, _)| {
                granted == party && granted_work == work && covers.covers(scope)
            })
            .map(|(_, _, _, grant)| grant.clone())
    }

    pub(crate) fn succeeds_now(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> bool {
        self.successions
            .lock()
            .unwrap()
            .contains(&(work.clone(), earlier.clone(), later.clone()))
    }
}

#[async_trait]
impl WorkRegisterHostFacts for Host {
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
        if !self.asked("seat") {
            return WorkRegisterSeatAnswer::NotKnown;
        }
        match self.seats.lock().unwrap().get(key) {
            Some(seat) => WorkRegisterSeatAnswer::Seated(*seat),
            None => WorkRegisterSeatAnswer::NotSeated,
        }
    }

    async fn decision_grant(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> WorkDecisionGrantAnswer {
        self.grant_asked.lock().unwrap().push(party.clone());
        if !self.asked("grant") {
            return WorkDecisionGrantAnswer::NotKnown;
        }
        match self.grant_now(party, work, scope) {
            Some(grant) => WorkDecisionGrantAnswer::Granted(grant),
            None => WorkDecisionGrantAnswer::NotGranted,
        }
    }

    async fn succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> WorkSuccessionAnswer {
        if !self.asked("succession") {
            return WorkSuccessionAnswer::NotKnown;
        }
        if !self.succeeds_now(work, earlier, later) {
            return WorkSuccessionAnswer::DoesNotSucceed;
        }
        let answer = if self.used_now(work, earlier, later) {
            WorkSuccessionAnswer::Used {
                generation: SUCCESSION_GENERATION,
            }
        } else {
            WorkSuccessionAnswer::Succeeds {
                generation: SUCCESSION_GENERATION,
            }
        };
        if let Some((key, seat)) = self.reseat_after_succession.lock().unwrap().take() {
            self.seats.lock().unwrap().insert(key, seat);
        }
        answer
    }

    /// The fake's record of uses is its `used` table: the use is written
    /// there, for a succession it recorded, at the one generation it
    /// keeps, once.
    async fn use_succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
        generation: u64,
    ) -> WorkSuccessionUseAnswer {
        if !self.asked("use") {
            return WorkSuccessionUseAnswer::NotKnown;
        }
        let row = (work.clone(), earlier.clone(), later.clone());
        let next = self.next_use.lock().unwrap().take();
        match next {
            Some(NextUse::Answers(answer)) => return answer,
            Some(NextUse::WrittenAndNotKnown) => {
                self.used.lock().unwrap().insert(row);
                return WorkSuccessionUseAnswer::NotKnown;
            }
            None => {}
        }
        if generation != SUCCESSION_GENERATION || !self.succeeds_now(work, earlier, later) {
            return WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::NoSuchRow);
        }
        if self.used.lock().unwrap().insert(row) {
            WorkSuccessionUseAnswer::Written
        } else {
            WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::AlreadyUsed)
        }
    }

    /// The fake's tables are its guard: the commit runs only while they
    /// still give every answer the input stands on.
    fn commit_while_current(
        &self,
        answers: &[WorkRegisterHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        self.held.lock().unwrap().push(answers.to_vec());
        let change = self.before_hold.lock().unwrap().take();
        if let Some(change) = change {
            change(self);
        }
        let current = answers.iter().all(|answer| match answer {
            WorkRegisterHostAnswer::Seat { key, seat } => {
                self.seats.lock().unwrap().get(key) == Some(seat)
            }
            WorkRegisterHostAnswer::Grant {
                party,
                work,
                scope,
                grant,
            } => self.grant_now(party, work, scope).as_ref() == Some(grant),
            WorkRegisterHostAnswer::Succession {
                work,
                earlier,
                later,
                generation,
                // A take-over is held on the succession standing as used.
            } => {
                *generation == SUCCESSION_GENERATION
                    && self.succeeds_now(work, earlier, later)
                    && self.used_now(work, earlier, later)
            }
        });
        if current {
            commit();
        }
        current.into()
    }
}

/// The stores a row runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreKind {
    /// The in-memory WorkGraph store and the register store beside it.
    Memory,
    /// One SQLite file that holds the WorkGraph and its register.
    Sqlite,
}

type Stores = (Arc<dyn WorkGraphStore>, Arc<dyn WorkRegisterStore>);

/// The SQLite store on its file in `dir`, as the WorkGraph's store and as
/// its register's.
#[cfg(not(target_arch = "wasm32"))]
fn sqlite_stores(dir: &tempfile::TempDir) -> Stores {
    let store =
        Arc::new(crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3")).unwrap());
    (store.clone(), store)
}

pub(crate) struct Rig {
    pub(crate) graph: Arc<dyn WorkGraphStore>,
    pub(crate) register: Arc<dyn WorkRegisterStore>,
    pub(crate) host: Arc<Host>,
    pub(crate) keys: Mutex<u64>,
    /// The directory of the SQLite store's file, kept while the rig lives.
    #[cfg(not(target_arch = "wasm32"))]
    file: Option<tempfile::TempDir>,
}

impl Rig {
    /// The liaison sits in generation 3, the worker in 4, the reviewer in 1,
    /// the analyst in 7, the chair in 5, the outsider in 2.
    pub(crate) fn on(kind: StoreKind) -> Self {
        let host = Host::default();
        host.seat("liaison", 3);
        host.seat("worker", 4);
        host.seat("reviewer", 1);
        host.seat("analyst", 7);
        host.seat("chair", 5);
        host.seat("outsider", 2);
        #[cfg(not(target_arch = "wasm32"))]
        let file = match kind {
            StoreKind::Memory => None,
            StoreKind::Sqlite => Some(tempfile::tempdir().unwrap()),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let stores = file.as_ref().map(sqlite_stores);
        #[cfg(target_arch = "wasm32")]
        let stores: Option<Stores> = None;
        let (graph, register) = stores.unwrap_or_else(|| {
            assert_eq!(kind, StoreKind::Memory, "no SQLite store on this target");
            let graph = Arc::new(MemoryWorkGraphStore::new());
            let register: Arc<dyn WorkRegisterStore> =
                Arc::new(MemoryWorkRegisterStore::beside(graph.clone()));
            let graph: Arc<dyn WorkGraphStore> = graph;
            (graph, register)
        });
        Self {
            graph,
            register,
            host: Arc::new(host),
            keys: Mutex::new(0),
            #[cfg(not(target_arch = "wasm32"))]
            file,
        }
    }

    /// Open the stores again. The SQLite store is opened anew on its file
    /// and nothing of the earlier handle is kept, so what is read after
    /// this is read from the file. The Memory stores have no other form
    /// than the one in memory and stay as they are.
    pub(crate) fn reopen(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(dir) = &self.file {
            let (graph, register) = sqlite_stores(dir);
            self.graph = graph;
            self.register = register;
        }
    }

    /// The SQLite store's file, on a rig that runs on it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn sqlite_path(&self) -> Option<std::path::PathBuf> {
        self.file
            .as_ref()
            .map(|dir| dir.path().join("workgraph.sqlite3"))
    }

    pub(crate) fn graph(&self) -> WorkGraphService {
        WorkGraphService::with_scope(self.graph.clone(), REALM, namespace())
    }

    pub(crate) fn unbound(&self) -> WorkRegisterService {
        let host: Arc<dyn WorkRegisterHostFacts> = self.host.clone();
        WorkRegisterService::new(self.graph(), self.register.clone()).with_host_facts(host)
    }

    /// The register's service over a store that releases the item `work`
    /// after the service looked and before the step is committed.
    pub(crate) fn released_before_commit(&self, work: &WorkItemId) -> WorkRegisterService {
        self.interleaved(Some(RegisterCommitChange::Release(work.clone())), None)
    }

    fn interleaved(
        &self,
        before_commit: Option<RegisterCommitChange>,
        during_read: Option<RegisterReadChange>,
    ) -> WorkRegisterService {
        let store = Arc::new(InterleavedRegisterStore {
            inner: self.register.clone(),
            graph: self.graph(),
            before_commit: Mutex::new(before_commit),
            during_read: Mutex::new(during_read),
            reseat_on_lookup: Mutex::new(None),
        });
        WorkRegisterService::new(self.graph(), store).with_host_facts(self.host.clone())
    }

    pub(crate) fn as_actor(&self, name: &str, generation: u64) -> WorkRegisterService {
        self.unbound().bound_to(actor(name, generation))
    }

    /// A fresh key: every input of a row is its own.
    pub(crate) fn key(&self) -> WorkAdmissionKey {
        let mut keys = self.keys.lock().unwrap();
        *keys += 1;
        WorkAdmissionKey::new(format!("register-row-{keys}")).unwrap()
    }

    pub(crate) fn request(&self, input: WorkRegisterInput) -> WorkRegisterRequest {
        WorkRegisterRequest::new(self.key(), input)
    }

    /// An item nobody claimed.
    pub(crate) async fn open_item(&self, title: &str) -> WorkItem {
        self.graph()
            .create(CreateWorkItemRequest {
                title: title.to_string(),
                ..CreateWorkItemRequest::default()
            })
            .await
            .unwrap()
    }

    /// An item `owner` holds.
    pub(crate) async fn held_item(&self, owner: &WorkOwnerKey, title: &str) -> WorkItem {
        let open = self.open_item(title).await;
        self.graph()
            .claim(ClaimWorkItemRequest {
                id: open.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: open.revision,
                owner: WorkOwner::new(owner.clone()),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .unwrap()
    }

    /// An item `owner` holds on a lease that runs out at `expires`.
    pub(crate) async fn leased_item(
        &self,
        owner: &WorkOwnerKey,
        title: &str,
        expires: chrono::DateTime<chrono::Utc>,
    ) -> WorkItem {
        let open = self.open_item(title).await;
        self.graph()
            .claim(ClaimWorkItemRequest {
                id: open.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: open.revision,
                owner: WorkOwner::new(owner.clone()),
                lease_seconds: None,
                lease_expires_at: Some(expires),
            })
            .await
            .unwrap()
    }

    /// Record in the graph that `child` is a part of `parent`.
    pub(crate) async fn part_of(&self, child: &WorkItem, parent: &WorkItem) {
        self.graph()
            .link(LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: WorkEdgeKind::Parent,
                from_id: child.id.clone(),
                to_id: parent.id.clone(),
            })
            .await
            .unwrap();
    }

    /// How many steps the register's ledger holds.
    pub(crate) async fn steps(&self) -> usize {
        self.register
            .register_events(REALM, &namespace())
            .await
            .unwrap()
            .len()
    }
}

/// The plan the liaison answers for, the migration delegated to the worker,
/// the reviewer consulted, the analyst informed, and the chair bound as
/// the decider for the release topics.
pub(crate) struct Seated {
    pub(crate) rig: Rig,
    pub(crate) plan: WorkItem,
    pub(crate) migration: WorkItem,
    pub(crate) responsibility: WorkResponsibilityId,
    /// The responsibility's version after the last committed input.
    pub(crate) version: u64,
}

impl Seated {
    pub(crate) async fn on(kind: StoreKind) -> Self {
        let rig = Rig::on(kind);
        let plan = rig.held_item(&member("liaison"), "release plan").await;
        let migration = rig.held_item(&member("worker"), "migration").await;
        rig.part_of(&migration, &plan).await;
        rig.host.grant(
            party("chair", 5),
            &plan.id,
            scope(&["release.cut", "release.scope"]),
        );
        let liaison = rig.as_actor("liaison", 3);
        let opened = committed(
            liaison
                .input(rig.request(WorkRegisterInput::open(plan.id.clone())))
                .await,
        );
        let responsibility = opened.responsibility_id.clone();
        let mut seated = Self {
            rig,
            plan,
            migration,
            responsibility,
            version: opened.responsibility_version,
        };
        let child_work = seated.migration.id.clone();
        seated
            .liaison(|id, version| {
                WorkRegisterInput::delegate(id, version, child_work, to("worker"))
            })
            .await;
        seated
            .liaison(|id, version| {
                WorkRegisterInput::name(id, version, to("reviewer"), WorkParticipantRole::Consulted)
            })
            .await;
        seated
            .liaison(|id, version| {
                WorkRegisterInput::name(id, version, to("analyst"), WorkParticipantRole::Informed)
            })
            .await;
        seated
            .liaison(|id, version| {
                WorkRegisterInput::bind_decider(
                    id,
                    version,
                    to("chair"),
                    scope(&["release.cut", "release.scope"]),
                )
            })
            .await;
        seated
    }

    /// One committed input by `name` in seat `generation`, made on the
    /// current version.
    pub(crate) async fn by(
        &mut self,
        name: &str,
        generation: u64,
        input: impl FnOnce(WorkResponsibilityId, u64) -> WorkRegisterInput,
    ) -> WorkRegisterReceipt {
        let service = self.rig.as_actor(name, generation);
        let request = self
            .rig
            .request(input(self.responsibility.clone(), self.version));
        let receipt = committed(service.input(request).await);
        self.version = receipt.responsibility_version;
        receipt
    }

    pub(crate) async fn liaison(
        &mut self,
        input: impl FnOnce(WorkResponsibilityId, u64) -> WorkRegisterInput,
    ) -> WorkRegisterReceipt {
        self.by("liaison", 3, input).await
    }

    /// The responsibility as stored, read past every party check: its
    /// version and everything else of it.
    pub(crate) async fn stored(&self) -> WorkResponsibility {
        self.rig
            .register
            .responsibility(REALM, &namespace(), &self.responsibility)
            .await
            .unwrap()
            .unwrap()
    }

    /// An input by `name` in seat `generation` on the current version,
    /// expected to be refused; nothing may be written by it.
    pub(crate) async fn refused(
        &self,
        name: &str,
        generation: u64,
        input: WorkRegisterInput,
    ) -> WorkRegisterRefusal {
        let steps = self.rig.steps().await;
        let stored = self.stored().await;
        let request = self.rig.request(input);
        let key = request.key.clone();
        let refused = refusal(self.rig.as_actor(name, generation).input(request).await);
        assert_eq!(
            self.rig.steps().await,
            steps,
            "a refused input wrote a step"
        );
        assert_eq!(
            self.stored().await,
            stored,
            "a refused input changed the responsibility"
        );
        assert_eq!(
            self.rig
                .register
                .register_input(REALM, &namespace(), &party(name, generation), &key)
                .await
                .unwrap(),
            None,
            "a refused input recorded its key"
        );
        refused
    }
}

use crate::{
    WorkInstructionCitationError as CitationError, WorkInstructionOrigin,
    WorkInstructionOriginRequest, WorkInstructionValidity,
};
use meerkat_core::{
    InstructionActiveRef, InstructionContentDigest, InstructionKey, InstructionLowering,
    InstructionNamespace, InstructionRevision, InstructionRunStart, InstructionSlot,
    RunStartInstructionOutcome, Session, SessionInstructionChange, SessionInstructionWrite,
};

const WORDS: &str = "  Keep the release notes verbatim.\nCheck café labels.  ";

fn record_words(session: &mut Session, slot: &InstructionSlot, revision: u64) {
    session
        .set_session_instruction(SessionInstructionWrite {
            slot: slot.clone(),
            revision: InstructionRevision::new(revision).unwrap(),
            change: SessionInstructionChange::Activate {
                body: WORDS.to_owned(),
                content_sha256: None,
            },
        })
        .unwrap();
}

fn apply_words(session: &mut Session) {
    assert!(matches!(
        session
            .apply_run_start_instructions(
                InstructionRunStart::FreshRun,
                InstructionLowering::MidConversation,
                None,
            )
            .unwrap(),
        RunStartInstructionOutcome::Applied { .. }
    ));
}

/// The host fixture explicitly supplies its own synthetic session. Only the
/// source owner may do this, independently of the register's reader checks.
struct Source<'a>(&'a Session);

impl crate::WorkInstructionSource for Source<'_> {
    fn for_proposal(
        &self,
        _principal: &WorkOwnerKey,
        realm: &str,
        ns: &WorkNamespace,
        _responsibility: &WorkResponsibilityId,
        _scope: &WorkDecisionScope,
        _slot: &InstructionSlot,
    ) -> Option<&Session> {
        assert_eq!(realm, REALM);
        assert_eq!(ns, &namespace());
        Some(self.0)
    }

    fn for_citation(
        &self,
        _principal: &WorkOwnerKey,
        realm: &str,
        ns: &WorkNamespace,
        _responsibility: &WorkResponsibilityId,
        _proposal: &WorkProposalId,
        _slot: &InstructionSlot,
    ) -> Option<&Session> {
        assert_eq!(realm, REALM);
        assert_eq!(ns, &namespace());
        Some(self.0)
    }
}

/// A principal participates as a consultant, not the chair. Keep no service
/// or store handle outside the rig so a reopen really drops the old handle.
#[path = "member_instruction_tests.rs"]
mod member_instruction_tests;

struct OperatorRow {
    seated: Seated,
    host: WorkActor,
    session: Session,
    slot: InstructionSlot,
}

impl OperatorRow {
    async fn on(kind: StoreKind) -> Self {
        let mut seated = Seated::on(kind).await;
        let key = WorkOwnerKey::principal("release-office").unwrap();
        let host = WorkActor::host_principal(key.clone()).unwrap();
        seated
            .liaison(|id, version| {
                WorkRegisterInput::name(
                    id,
                    version,
                    WorkOrderDesignation::local(key),
                    WorkParticipantRole::Consulted,
                )
            })
            .await;
        let slot = InstructionSlot {
            namespace: InstructionNamespace::new("release").unwrap(),
            key: InstructionKey::new("notes").unwrap(),
        };
        let mut session = Session::new();
        record_words(&mut session, &slot, 3);
        apply_words(&mut session);
        Self {
            seated,
            host,
            session,
            slot,
        }
    }

    fn proposer(&self) -> WorkRegisterService {
        self.seated.rig.unbound().bound_to(self.host.clone())
    }

    async fn propose_as(
        &mut self,
        actor: &WorkActor,
        key: WorkAdmissionKey,
    ) -> WorkRegisterReceipt {
        let outcome = self
            .seated
            .rig
            .unbound()
            .bound_to(actor.clone())
            .propose_operator_instruction(
                key,
                self.seated.responsibility.clone(),
                self.seated.version,
                scope(&["release.cut"]),
                &Source(&self.session),
                &self.slot,
            )
            .await
            .unwrap();
        let WorkRegisterOutcome::Committed { receipt } = outcome else {
            panic!("expected a new operator proposal, got {outcome:?}");
        };
        self.seated.version = receipt.responsibility_version;
        receipt
    }

    async fn propose(&mut self) -> WorkProposalId {
        self.propose_as(&self.host.clone(), self.seated.rig.key())
            .await
            .proposal_id
            .unwrap()
    }

    async fn approve(&mut self, proposal: &WorkProposalId) -> WorkRegisterReceipt {
        self.seated
            .by("chair", 5, |id, version| {
                WorkRegisterInput::rule(
                    id,
                    version,
                    proposal.clone(),
                    WorkVerdict::Approved,
                    "Agreed.",
                )
            })
            .await
    }

    async fn cite(
        &self,
        proposal: &WorkProposalId,
    ) -> Result<crate::WorkInstructionCitation, CitationError> {
        self.proposer()
            .cite_operator_instruction(
                &Source(&self.session),
                &self.slot,
                &self.seated.responsibility,
                proposal,
            )
            .await
    }
}

/// The host's message archive is independent of the applied instruction.
/// The session itself cannot identify the person who wrote the message.
struct MessageSource<'a> {
    row: &'a OperatorRow,
    principal: &'a WorkOwnerKey,
    proposal: Option<&'a WorkProposalId>,
    message: Option<&'a WorkInstructionOrigin>,
    validity: Option<WorkInstructionValidity>,
}

impl MessageSource<'_> {
    fn check_request(&self, request: &WorkInstructionOriginRequest<'_>) {
        assert_eq!(request.principal, self.principal);
        assert_eq!(request.realm_id, REALM);
        assert_eq!(request.namespace, &namespace());
        assert_eq!(request.responsibility, &self.row.seated.responsibility);
        assert_eq!(request.proposal, self.proposal);
        assert_eq!(request.session_id, self.row.session.id());
        assert_eq!(request.instruction, &self.row.message().instruction);
    }
}

impl crate::WorkInstructionSource for MessageSource<'_> {
    fn for_proposal(
        &self,
        principal: &WorkOwnerKey,
        realm: &str,
        ns: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        _scope: &WorkDecisionScope,
        slot: &InstructionSlot,
    ) -> Option<&Session> {
        assert!(self.proposal.is_none());
        assert_eq!(principal, self.principal);
        assert_eq!(realm, REALM);
        assert_eq!(ns, &namespace());
        assert_eq!(responsibility, &self.row.seated.responsibility);
        assert_eq!(slot, &self.row.slot);
        Some(&self.row.session)
    }

    fn for_citation(
        &self,
        principal: &WorkOwnerKey,
        realm: &str,
        ns: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
        slot: &InstructionSlot,
    ) -> Option<&Session> {
        assert_eq!(self.proposal, Some(proposal));
        assert_eq!(principal, self.principal);
        assert_eq!(realm, REALM);
        assert_eq!(ns, &namespace());
        assert_eq!(responsibility, &self.row.seated.responsibility);
        assert_eq!(slot, &self.row.slot);
        Some(&self.row.session)
    }

    fn original_message(
        &self,
        request: &WorkInstructionOriginRequest<'_>,
    ) -> Option<WorkInstructionOrigin> {
        self.check_request(request);
        Some(
            self.message
                .expect("a legacy proposal must not consult the archive")
                .clone(),
        )
    }

    fn citation_validity(
        &self,
        request: &WorkInstructionOriginRequest<'_>,
    ) -> WorkInstructionValidity {
        self.check_request(request);
        self.validity
            .expect("only a verified source may be checked for citation")
    }
}

impl OperatorRow {
    fn message(&self) -> WorkInstructionOrigin {
        WorkInstructionOrigin {
            session_id: self.session.id().clone(),
            instruction: InstructionActiveRef {
                namespace: self.slot.namespace.clone(),
                key: self.slot.key.clone(),
                revision: InstructionRevision::new(3).unwrap(),
                content_sha256: InstructionContentDigest::for_body(WORDS),
                body_bytes: WORDS.len() as u64,
            },
            speaker: WorkOwnerKey::principal("mira").unwrap(),
            channel: "release-review".into(),
            message_id: "notes-417".into(),
            message_revision: "v2".into(),
            authored_at: "2026-09-11T13:28:05.127Z".parse().unwrap(),
            words: WORDS.to_owned(),
        }
    }

    async fn propose_message(
        &self,
        key: &WorkAdmissionKey,
        message: &WorkInstructionOrigin,
    ) -> Result<WorkRegisterOutcome, CitationError> {
        self.proposer()
            .propose_operator_instruction(
                key.clone(),
                self.seated.responsibility.clone(),
                self.seated.version,
                scope(&["release.cut"]),
                &MessageSource {
                    row: self,
                    principal: self.host.owner_key().unwrap(),
                    proposal: None,
                    message: Some(message),
                    validity: None,
                },
                &self.slot,
            )
            .await
    }
}

/// An adapter with exactly the pre-citation store methods. In particular it
/// does not override `proposal_commitment`, even if the inner store has it.
struct BeforeProposalLookup(Arc<dyn WorkRegisterStore>);

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl WorkRegisterStore for BeforeProposalLookup {
    async fn register_time_utc(&self) -> Result<chrono::DateTime<chrono::Utc>, WorkGraphError> {
        self.0.register_time_utc().await
    }

    async fn commit_step(
        &self,
        step: WorkRegisterStepCommit,
        hold: Option<&dyn crate::WorkRegisterCommitHold>,
    ) -> Result<WorkRegisterHeldStepOutcome, WorkGraphError> {
        self.0.commit_step(step, hold).await
    }

    async fn responsibility(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
        id: &WorkResponsibilityId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError> {
        self.0.responsibility(realm, namespace, id).await
    }

    async fn responsibility_for_work(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
        work: &WorkItemId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError> {
        self.0.responsibility_for_work(realm, namespace, work).await
    }

    async fn delegated_under(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
        parent: &WorkResponsibilityId,
    ) -> Result<Vec<WorkResponsibility>, WorkGraphError> {
        self.0.delegated_under(realm, namespace, parent).await
    }

    async fn proposal(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
        id: &WorkProposalId,
    ) -> Result<Option<WorkProposal>, WorkGraphError> {
        self.0.proposal(realm, namespace, id).await
    }

    async fn proposals_of(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
        owner: &WorkResponsibilityId,
    ) -> Result<Vec<WorkProposal>, WorkGraphError> {
        self.0.proposals_of(realm, namespace, owner).await
    }

    async fn ruling(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
        id: &WorkRulingId,
    ) -> Result<Option<WorkRuling>, WorkGraphError> {
        self.0.ruling(realm, namespace, id).await
    }

    async fn rulings_of(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
        owner: &WorkResponsibilityId,
    ) -> Result<Vec<WorkRuling>, WorkGraphError> {
        self.0.rulings_of(realm, namespace, owner).await
    }

    async fn register_input(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkRegisterReceipt>, WorkGraphError> {
        self.0.register_input(realm, namespace, caller, key).await
    }

    async fn register_events(
        &self,
        realm: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkRegisterEvent>, WorkGraphError> {
        self.0.register_events(realm, namespace).await
    }
}

async fn operator_instruction_citation_without_lookup_refuses_only_the_citation(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let legacy = |row: &OperatorRow| {
        let rig = &row.seated.rig;
        WorkRegisterService::new(
            rig.graph(),
            Arc::new(BeforeProposalLookup(rig.register.clone())),
        )
        .with_host_facts(rig.host.clone())
        .bound_to(row.host.clone())
    };
    let owner = row.seated.responsibility.clone();
    let plain = row.seated.rig.request(WorkRegisterInput::propose(
        owner.clone(),
        row.seated.version,
        scope(&["release.cut"]),
        WORDS,
    ));
    let first = committed(legacy(&row).input(plain.clone()).await);
    let version = first.responsibility_version;
    let key = row.seated.rig.key();
    let written = legacy(&row)
        .propose_operator_instruction(
            key.clone(),
            owner.clone(),
            version,
            scope(&["release.cut"]),
            &Source(&row.session),
            &row.slot,
        )
        .await
        .unwrap();
    let WorkRegisterOutcome::Committed { receipt } = written else {
        panic!("the proposal does not require a lookup by proposal id");
    };
    row.seated.version = receipt.responsibility_version;
    let id = receipt.proposal_id.clone().unwrap();
    row.approve(&id).await;
    row.seated.rig.reopen();
    let reader = legacy(&row);
    let before = row.seated.rig.steps().await;
    let expected = row.proposer().readback(&owner).await.unwrap();
    assert_eq!(reader.readback(&owner).await.unwrap(), expected);
    assert!(matches!(
        reader
            .cite_operator_instruction(&Source(&row.session), &row.slot, &owner, &id)
            .await,
        Err(CitationError::Register(WorkRegisterError::Graph(
            WorkGraphError::UnsupportedBackend(_)
        )))
    ));
    assert_eq!(
        reader.readback_for_work(&row.seated.plan.id).await.unwrap(),
        expected
    );
    assert_eq!(
        reader.input(plain).await.unwrap(),
        WorkRegisterOutcome::Replayed { receipt: first }
    );
    assert_eq!(
        reader
            .propose_operator_instruction(
                key,
                owner,
                version,
                scope(&["release.cut"]),
                &Source(&row.session),
                &row.slot,
            )
            .await
            .unwrap(),
        WorkRegisterOutcome::Replayed { receipt }
    );
    assert_eq!(row.cite(&id).await.unwrap().words(), WORDS);
    assert_eq!(before, row.seated.rig.steps().await);
}

async fn operator_instruction_citation_requires_the_source_owners_current_read(kind: StoreKind) {
    struct ReadOnly<'a> {
        row: &'a OperatorRow,
        proposal: &'a WorkProposalId,
        reader: &'a WorkOwnerKey,
        available: bool,
    }

    impl crate::WorkInstructionSource for ReadOnly<'_> {
        fn for_proposal(
            &self,
            principal: &WorkOwnerKey,
            realm: &str,
            ns: &WorkNamespace,
            owner: &WorkResponsibilityId,
            decision: &WorkDecisionScope,
            slot: &InstructionSlot,
        ) -> Option<&Session> {
            assert_eq!(principal, self.reader);
            assert_eq!(realm, REALM);
            assert_eq!(ns, &namespace());
            assert_eq!(owner, &self.row.seated.responsibility);
            assert_eq!(decision, &scope(&["release.cut"]));
            assert_eq!(slot, &self.row.slot);
            None
        }

        fn for_citation(
            &self,
            principal: &WorkOwnerKey,
            realm: &str,
            ns: &WorkNamespace,
            owner: &WorkResponsibilityId,
            proposal: &WorkProposalId,
            slot: &InstructionSlot,
        ) -> Option<&Session> {
            assert_eq!(principal, self.reader);
            assert_eq!(realm, REALM);
            assert_eq!(ns, &namespace());
            assert_eq!(owner, &self.row.seated.responsibility);
            assert_eq!(proposal, self.proposal);
            assert_eq!(slot, &self.row.slot);
            self.available.then_some(&self.row.session)
        }
    }

    let mut row = OperatorRow::on(kind).await;
    let reader = WorkOwnerKey::principal("proofreader").unwrap();
    let actor = WorkActor::host_principal(reader.clone()).unwrap();
    row.seated
        .liaison(|id, version| {
            WorkRegisterInput::name(
                id,
                version,
                WorkOrderDesignation::local(reader.clone()),
                WorkParticipantRole::Consulted,
            )
        })
        .await;
    let proposal = row.propose().await;
    row.approve(&proposal).await;
    row.seated.rig.reopen();
    let rig = &row.seated.rig;
    let owner = &row.seated.responsibility;
    let service = rig.unbound().bound_to(actor.clone());
    let before = service.readback(owner).await.unwrap();
    let steps = rig.steps().await;
    let mut source = ReadOnly {
        row: &row,
        proposal: &proposal,
        reader: &reader,
        available: true,
    };
    let cited = service
        .cite_operator_instruction(&source, &row.slot, owner, &proposal)
        .await
        .unwrap();
    assert_eq!(cited.proposed_by(), &row.host.record());
    assert_eq!(
        cited.original_speaker(),
        crate::WorkInstructionSpeaker::Unavailable
    );
    let key = rig.key();
    assert!(matches!(
        service
            .propose_operator_instruction(
                key.clone(),
                owner.clone(),
                row.seated.version,
                scope(&["release.cut"]),
                &source,
                &row.slot,
            )
            .await,
        Err(CitationError::Unavailable)
    ));
    assert_eq!(
        rig.register
            .register_input(REALM, &namespace(), actor.party(), &key)
            .await
            .unwrap(),
        None
    );
    source.available = false;
    assert!(matches!(
        service
            .cite_operator_instruction(&source, &row.slot, owner, &proposal)
            .await,
        Err(CitationError::Unavailable)
    ));
    assert_eq!(service.readback(owner).await.unwrap(), before);
    assert_eq!(rig.steps().await, steps);
}

async fn operator_instruction_origin_requires_the_exact_message_on_write_and_read(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let key = row.seated.rig.key();
    let steps = row.seated.rig.steps().await;
    let invalid: &[fn(&mut WorkInstructionOrigin)] = &[
        |m| m.session_id = Session::new().id().clone(),
        |m| m.instruction.revision = InstructionRevision::new(2).unwrap(),
        |m| m.speaker = member("chair"),
        |m| m.words = "Preserve the wording and verify the labels.".into(),
        |m| m.words = WORDS.trim().into(),
        |m| m.channel = " ".into(),
        |m| m.message_id.clear(),
        |m| m.message_revision = "\t".into(),
        |m| m.channel = "release\nreview".into(),
        |m| m.message_id = "x".repeat(crate::register::WORK_REGISTER_REF_MAX_BYTES + 1),
    ];
    for change in invalid {
        let mut message = row.message();
        change(&mut message);
        assert!(matches!(
            row.propose_message(&key, &message).await,
            Err(CitationError::Unavailable)
        ));
    }
    assert_eq!(steps, row.seated.rig.steps().await);
    let WorkRegisterOutcome::Committed { receipt } =
        row.propose_message(&key, &row.message()).await.unwrap()
    else {
        panic!("a refused message must leave the key free");
    };
    row.seated.version = receipt.responsibility_version;
    let proposal = receipt.proposal_id.unwrap();
    row.approve(&proposal).await;
    for change in invalid {
        let mut message = row.message();
        change(&mut message);
        let source = MessageSource {
            row: &row,
            principal: row.host.owner_key().unwrap(),
            proposal: Some(&proposal),
            message: Some(&message),
            validity: None,
        };
        assert!(matches!(
            row.proposer()
                .cite_operator_instruction_with_origin(
                    &source,
                    &row.slot,
                    &row.seated.responsibility,
                    &proposal
                )
                .await,
            Err(CitationError::Unavailable)
        ));
    }
}

async fn operator_instruction_origin_binds_one_message_to_the_proposal(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let reader = WorkOwnerKey::principal("proofreader").unwrap();
    row.seated
        .liaison(|id, version| {
            WorkRegisterInput::name(
                id,
                version,
                WorkOrderDesignation::local(reader.clone()),
                WorkParticipantRole::Consulted,
            )
        })
        .await;
    let legacy = row.propose().await;
    row.approve(&legacy).await;
    let message = row.message();
    let key = row.seated.rig.key();
    let before = row.seated.rig.steps().await;
    let WorkRegisterOutcome::Committed { receipt } =
        row.propose_message(&key, &message).await.unwrap()
    else {
        panic!("expected a new proposal");
    };
    row.seated.rig.reopen();
    assert_eq!(
        row.propose_message(&key, &message).await.unwrap(),
        WorkRegisterOutcome::Replayed {
            receipt: receipt.clone()
        }
    );
    let mut edited = message.clone();
    edited.message_revision = "v3".into();
    assert!(matches!(
        row.propose_message(&key, &edited).await,
        Ok(WorkRegisterOutcome::Conflict { .. })
    ));
    assert_eq!(before + 1, row.seated.rig.steps().await);
    row.seated.version = receipt.responsibility_version;
    let proposal = receipt.proposal_id.unwrap();
    // Verified authorship alone is insufficient for a decision citation.
    let pending = MessageSource {
        row: &row,
        principal: row.host.owner_key().unwrap(),
        proposal: Some(&proposal),
        message: Some(&message),
        validity: Some(WorkInstructionValidity::Current),
    };
    assert!(matches!(
        row.proposer()
            .cite_operator_instruction_with_origin(
                &pending,
                &row.slot,
                &row.seated.responsibility,
                &proposal,
            )
            .await,
        Err(CitationError::NotApproved)
    ));
    row.approve(&proposal).await;
    row.seated.rig.reopen();
    row.session =
        Session::from_persisted_bytes(&row.session.to_persisted_bytes().unwrap()).unwrap();

    let service = row
        .seated
        .rig
        .unbound()
        .bound_to(WorkActor::host_principal(reader.clone()).unwrap());
    let owner = &row.seated.responsibility;
    let source = MessageSource {
        row: &row,
        principal: &reader,
        proposal: Some(&proposal),
        message: Some(&message),
        validity: Some(WorkInstructionValidity::Current),
    };
    let steps = row.seated.rig.steps().await;
    let (citation, origin) = service
        .cite_operator_instruction_with_origin(&source, &row.slot, owner, &proposal)
        .await
        .unwrap();
    assert_eq!(origin.as_ref(), Some(&message));
    assert_eq!(citation.words(), WORDS);
    assert_eq!(citation.proposed_by(), &row.host.record());
    assert_eq!(citation.approval().decider, actor("chair", 5).record());
    assert_eq!(
        citation.original_speaker(),
        crate::WorkInstructionSpeaker::Unavailable
    );
    assert_eq!(
        service
            .cite_operator_instruction(&source, &row.slot, owner, &proposal)
            .await
            .unwrap(),
        citation
    );

    // The same instruction was admitted earlier without a message. The
    // host cannot supply authorship retroactively, even for identical words.
    let legacy_source = MessageSource {
        proposal: Some(&legacy),
        message: None,
        ..source
    };
    assert_eq!(
        service
            .cite_operator_instruction_with_origin(&legacy_source, &row.slot, owner, &legacy)
            .await
            .unwrap(),
        (row.cite(&legacy).await.unwrap(), None)
    );
    assert!(matches!(
        service
            .cite_operator_instruction_with_origin(
                &Source(&row.session),
                &row.slot,
                owner,
                &proposal
            )
            .await,
        Err(CitationError::Unrelated)
    ));
    for changed in [
        edited,
        WorkInstructionOrigin {
            speaker: reader.clone(),
            ..message.clone()
        },
        WorkInstructionOrigin {
            channel: "release-archive".into(),
            ..message.clone()
        },
        WorkInstructionOrigin {
            message_id: "notes-418".into(),
            ..message.clone()
        },
        WorkInstructionOrigin {
            authored_at: message.authored_at + chrono::Duration::nanoseconds(1),
            ..message.clone()
        },
    ] {
        let other = MessageSource {
            message: Some(&changed),
            validity: None,
            ..source
        };
        assert!(matches!(
            service
                .cite_operator_instruction_with_origin(&other, &row.slot, owner, &proposal)
                .await,
            Err(CitationError::Unrelated)
        ));
    }
    assert_eq!(steps, row.seated.rig.steps().await);
}

/// A snapshot predates a supersession. Restoring it makes the old ruling
/// operative in the restored register, but cannot roll back the source
/// owner's independent withdrawal or the archive's disclosure policy.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restoring_an_older_approval_preserves_its_audit_without_reviving_the_source() {
    struct Archive<'a> {
        reader: &'a WorkOwnerKey,
        responsibility: &'a WorkResponsibilityId,
        proposal: &'a WorkProposalId,
        message: &'a WorkInstructionOrigin,
        allow_read: bool,
    }
    impl crate::WorkInstructionHistory for Archive<'_> {
        fn original_for_history(
            &self,
            principal: &WorkOwnerKey,
            realm: &str,
            ns: &WorkNamespace,
            responsibility: &WorkResponsibilityId,
            proposal: &WorkProposalId,
        ) -> Option<WorkInstructionOrigin> {
            assert_eq!(principal, self.reader);
            assert_eq!(realm, REALM);
            assert_eq!(ns, &namespace());
            assert_eq!(responsibility, self.responsibility);
            assert_eq!(proposal, self.proposal);
            self.allow_read.then(|| self.message.clone())
        }
    }

    let mut row = OperatorRow::on(StoreKind::Sqlite).await;
    let message = row.message();
    let WorkRegisterOutcome::Committed { receipt } = row
        .propose_message(&row.seated.rig.key(), &message)
        .await
        .unwrap()
    else {
        panic!("expected a new proposal");
    };
    row.seated.version = receipt.responsibility_version;
    let proposal = receipt.proposal_id.unwrap();
    // A reviewer reads the wording as permission for one publication.
    // The source itself says nothing about permitting publication.
    let interpretation = crate::WorkDecisionInterpretation {
        quote: WORDS.to_owned(),
        strength: crate::WorkDecisionStrength::Permission,
        certainty: crate::WorkDecisionCertainty::High,
        duration: crate::WorkDecisionDuration::Once,
        context: "The labels were checked before this release.".into(),
    };
    let answer = row.seated.rig.request(
        WorkRegisterInput::answer(
            row.seated.responsibility.clone(),
            row.seated.version,
            proposal.clone(),
            "Publish the release notes.",
        )
        .with_interpretation(interpretation.clone()),
    );
    let answered = committed(
        row.seated
            .rig
            .as_actor("reviewer", 1)
            .input(answer.clone())
            .await,
    );
    row.seated.version = answered.responsibility_version;
    let ruling = row.approve(&proposal).await.ruling_id.unwrap();
    let owner = row.seated.responsibility.clone();
    let principal = row.host.owner_key().unwrap().clone();
    let source = MessageSource {
        row: &row,
        principal: &principal,
        proposal: Some(&proposal),
        message: Some(&message),
        validity: Some(WorkInstructionValidity::Current),
    };
    let (approved, origin) = row
        .proposer()
        .cite_operator_instruction_with_origin(&source, &row.slot, &owner, &proposal)
        .await
        .unwrap();
    assert_eq!(origin.as_ref(), Some(&message));
    assert_eq!(approved.approval().id, ruling);
    let events = row
        .seated
        .rig
        .register
        .register_events(REALM, &namespace())
        .await
        .unwrap();
    let session = row.session.to_persisted_bytes().unwrap();

    // Take a consistent copy including any committed WAL pages. Leave
    // the original file in place for the later rejection.
    let backup = tempfile::tempdir().unwrap();
    let path = backup.path().join("workgraph.sqlite3");
    rusqlite::Connection::open_with_flags(
        row.seated.rig.sqlite_path().unwrap(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
    .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
    .unwrap();

    let replacement = row.propose().await;
    row.seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(id, version, replacement, WorkVerdict::Rejected, "Hold.")
                .superseding(ruling.clone())
        })
        .await;
    assert_eq!(
        row.proposer().readback(&owner).await.unwrap().superseded[0]
            .ruling
            .id,
        ruling
    );

    row.session
        .set_session_instruction(SessionInstructionWrite {
            slot: row.slot.clone(),
            revision: InstructionRevision::new(4).unwrap(),
            change: SessionInstructionChange::Revoke,
        })
        .unwrap();
    apply_words(&mut row.session);

    // Restore the earlier graph and session. The host still knows about
    // the withdrawal even though both restored records predate it.
    let (graph, register) = sqlite_stores(&backup);
    let reader = WorkRegisterService::new(
        WorkGraphService::with_scope(graph, REALM, namespace()),
        register.clone(),
    )
    .with_host_facts(Rig::on(StoreKind::Memory).host)
    .bound_to(row.host.clone());
    row.session = Session::from_persisted_bytes(&session).unwrap();
    let restored = reader.readback(&owner).await.unwrap();
    let trace = restored.decision_trace_by_id(&ruling).unwrap();
    assert_eq!(&trace.decision.ruling, approved.approval());
    let recorded = trace.proposal.unwrap();
    assert_eq!(recorded.id, proposal);
    assert_eq!(recorded.question, WORDS);
    assert_eq!(recorded.answers, approved.answers());
    assert_eq!(recorded.answers[0].by, actor("reviewer", 1).record());
    assert_eq!(
        recorded.answers[0].interpretation.as_ref(),
        Some(&interpretation)
    );

    // Replaying the historical answer can recover its receipt, but even
    // changing just its duration must not upgrade the reviewer's reading.
    let reviewer = reader.clone().bound_to(actor("reviewer", 1));
    assert_eq!(
        reviewer.input(answer.clone()).await.unwrap(),
        WorkRegisterOutcome::Replayed { receipt: answered }
    );
    let standing = crate::WorkDecisionInterpretation {
        duration: crate::WorkDecisionDuration::Standing,
        ..interpretation
    };
    assert!(matches!(
        reviewer
            .input(WorkRegisterRequest::new(
                answer.key,
                answer.input.with_interpretation(standing)
            ))
            .await,
        Ok(WorkRegisterOutcome::Conflict {
            step: WorkRegisterStep::Answer,
            ..
        })
    ));

    let mut archive = Archive {
        reader: &principal,
        responsibility: &owner,
        proposal: &proposal,
        message: &message,
        allow_read: true,
    };
    assert_eq!(
        reader
            .historical_instruction_origin(&archive, &owner, &proposal)
            .await
            .unwrap(),
        message
    );
    // The original is still in the archive, but this reader has lost access.
    archive.allow_read = false;
    assert!(matches!(
        reader
            .historical_instruction_origin(&archive, &owner, &proposal)
            .await,
        Err(CitationError::Unavailable)
    ));
    let action = crate::WorkInstructionContextRequest {
        session: row.session.id(),
        slot: &row.slot,
        responsibility: &owner,
        proposal: &proposal,
        ruling: &ruling,
        work: &row.seated.plan.id,
        topic: &WorkDecisionTopic::new("release.cut").unwrap(),
    };
    let digest = restored
        .decision_digest_for_action(action.work, action.topic)
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(digest.as_str()).unwrap();
    assert_eq!(
        value["operative"][0]["ruling_id"],
        serde_json::json!(ruling)
    );
    assert_eq!(value["grants_permission"], false);
    assert!(!digest.as_str().contains("Publish the release notes."));

    let elapsed = register.register_time_utc().await.unwrap() - chrono::Duration::days(1);
    for validity in [
        WorkInstructionValidity::Withdrawn,
        WorkInstructionValidity::Until(elapsed),
    ] {
        let current_source = MessageSource {
            row: &row,
            principal: &principal,
            proposal: Some(&proposal),
            message: Some(&message),
            validity: Some(validity),
        };
        let citation = reader
            .cite_operator_instruction_with_origin(&current_source, &row.slot, &owner, &proposal)
            .await;
        let context = reader
            .operator_instruction_context(&current_source, &action)
            .await;
        for result in [citation.map(|_| ()), context.map(|_| ())] {
            assert!(matches!(
                (validity, result),
                (
                    WorkInstructionValidity::Withdrawn,
                    Err(CitationError::Withdrawn)
                ) | (
                    WorkInstructionValidity::Until(_),
                    Err(CitationError::Expired)
                )
            ));
        }
    }
    assert_eq!(reader.readback(&owner).await.unwrap(), restored);
    assert_eq!(
        register.register_events(REALM, &namespace()).await.unwrap(),
        events
    );
}

async fn operator_instruction_citation_requires_the_recorded_approval(kind: StoreKind) {
    const READING: &str = "I interpret this as approval to publish.";
    let mut row = OperatorRow::on(kind).await;
    let proposal = row.propose().await;
    assert!(matches!(
        row.cite(&proposal).await,
        Err(CitationError::NotApproved)
    ));
    row.seated
        .by("reviewer", 1, |id, version| {
            WorkRegisterInput::answer(id, version, proposal.clone(), READING)
        })
        .await;
    assert!(matches!(
        row.cite(&proposal).await,
        Err(CitationError::NotApproved)
    ));
    let ruling = row.approve(&proposal).await.ruling_id.unwrap();
    row.seated.rig.reopen();
    row.session =
        Session::from_persisted_bytes(&row.session.to_persisted_bytes().unwrap()).unwrap();
    let before = row.seated.rig.steps().await;
    let cited = row.cite(&proposal).await.unwrap();
    assert_eq!(cited.session_id(), row.session.id());
    assert_eq!(cited.instruction().slot(), row.slot);
    assert_eq!(cited.instruction().revision.get(), 3);
    assert_eq!(
        cited.instruction().content_sha256,
        InstructionContentDigest::for_body(WORDS)
    );
    assert_eq!(cited.instruction().body_bytes, WORDS.len() as u64);
    assert_eq!(cited.words(), WORDS);
    assert_eq!(
        cited.original_speaker(),
        crate::WorkInstructionSpeaker::Unavailable
    );
    assert_eq!(cited.proposed_by(), &row.host.record());
    assert_eq!(cited.answers().len(), 1);
    assert_eq!(cited.answers()[0].text, READING);
    assert_eq!(cited.answers()[0].by, actor("reviewer", 1).record());
    assert_eq!(cited.approval().id, ruling);
    assert_eq!(cited.approval().proposal, proposal);
    assert_eq!(cited.approval().responsibility, row.seated.responsibility);
    assert_eq!(cited.approval().scope, scope(&["release.cut"]));
    assert_eq!(cited.approval().affects, [row.seated.plan.id.clone()]);
    assert_eq!(cited.approval().decider, actor("chair", 5).record());
    assert_eq!(cited.approval().grant, chair_grant());
    assert_eq!(cited.approval().statement, "Agreed.");
    assert_eq!(before, row.seated.rig.steps().await);
}

async fn operator_instruction_citation_rechecks_host_validity_without_changing_the_decision(
    kind: StoreKind,
) {
    use WorkInstructionValidity::{Current, Unavailable, Until, Withdrawn};

    let mut row = OperatorRow::on(kind).await;
    let proposal = row.propose().await;
    row.seated
        .by("reviewer", 1, |id, version| {
            WorkRegisterInput::answer(
                id,
                version,
                proposal.clone(),
                "I thought this expired on 2000-01-01.",
            )
            .with_interpretation(crate::WorkDecisionInterpretation {
                quote: WORDS.to_owned(),
                strength: crate::WorkDecisionStrength::Request,
                certainty: crate::WorkDecisionCertainty::Low,
                duration: crate::WorkDecisionDuration::Once,
                context: "I read this as applying to one release.".into(),
            })
        })
        .await;
    let ruling = row.approve(&proposal).await.ruling_id.unwrap();
    row.seated.rig.reopen();
    let reader = row.proposer();
    let owner = &row.seated.responsibility;
    let request = crate::WorkInstructionContextRequest {
        session: row.session.id(),
        slot: &row.slot,
        responsibility: owner,
        proposal: &proposal,
        ruling: &ruling,
        work: &row.seated.plan.id,
        topic: &WorkDecisionTopic::new("release.cut").unwrap(),
    };
    let before = reader.readback(owner).await.unwrap();
    let steps = row.seated.rig.steps().await;
    let session = row.session.to_persisted_bytes().unwrap();
    let now = row.seated.rig.register.register_time_utc().await.unwrap();
    let deadline = now + chrono::Duration::days(1);
    let mut source = MessageSource {
        row: &row,
        principal: row.host.owner_key().unwrap(),
        proposal: Some(&proposal),
        message: None,
        validity: Some(Until(deadline)),
    };

    // Only the host supplies a deadline. Neither an answer nor a prior
    // citation supplies one for a later read.
    let default = row.cite(&proposal).await.unwrap();
    assert_eq!(default.expires_at(), None);
    let citation = reader
        .cite_operator_instruction(&source, &row.slot, owner, &proposal)
        .await
        .unwrap();
    assert_eq!(citation.expires_at(), Some(deadline));
    assert_eq!(citation.approval(), default.approval());
    let context = reader
        .operator_instruction_context(&source, &request)
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
    assert_eq!(value["expires_at"], serde_json::json!(deadline));
    assert_eq!(value["grants_permission"], false);

    for validity in [
        Until(now - chrono::Duration::days(1)),
        Withdrawn,
        Unavailable,
    ] {
        source.validity = Some(validity);
        let citation = reader
            .cite_operator_instruction(&source, &row.slot, owner, &proposal)
            .await;
        let context = reader.operator_instruction_context(&source, &request).await;
        for result in [citation.map(|_| ()), context.map(|_| ())] {
            assert!(matches!(
                (validity, result),
                (Until(_), Err(CitationError::Expired))
                    | (Withdrawn, Err(CitationError::Withdrawn))
                    | (Unavailable, Err(CitationError::Unavailable))
            ));
        }
    }
    source.validity = Some(Current);
    assert_eq!(
        reader
            .cite_operator_instruction(&source, &row.slot, owner, &proposal)
            .await
            .unwrap(),
        default
    );
    let context = reader
        .operator_instruction_context(&source, &request)
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
    assert!(value.get("expires_at").is_none());
    assert_eq!(reader.readback(owner).await.unwrap(), before);
    assert_eq!(row.seated.rig.steps().await, steps);
    assert_eq!(row.session.to_persisted_bytes().unwrap(), session);
}

/// The host authorizes specific proposals. A second decision can commit
/// while the host opens its source, after the register's initial selection.
struct ActionReader {
    row: Arc<OperatorRow>,
    allowed: Mutex<Vec<WorkProposalId>>,
    during_open: Mutex<Option<WorkRegisterRequest>>,
    evidence: Mutex<(Option<WorkInstructionOrigin>, WorkInstructionValidity)>,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl crate::WorkInstructionReader for ActionReader {
    async fn open(
        &self,
        principal: &WorkOwnerKey,
        realm: &str,
        ns: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
        slot: &InstructionSlot,
    ) -> Option<Arc<dyn crate::WorkInstructionSource + Send>> {
        if !self.allowed.lock().unwrap().contains(proposal) {
            return None;
        }
        let (message, validity) = self.evidence.lock().unwrap().clone();
        let guard = ActionSource {
            row: self.row.clone(),
            proposal: proposal.clone(),
            message,
            validity,
        };
        crate::WorkInstructionSource::for_citation(
            &guard,
            principal,
            realm,
            ns,
            responsibility,
            proposal,
            slot,
        )?;
        let competing = self.during_open.lock().unwrap().take();
        if let Some(input) = competing {
            committed(self.row.seated.rig.as_actor("chair", 5).input(input).await);
        }
        Some(Arc::new(guard))
    }
}

struct ActionSource {
    row: Arc<OperatorRow>,
    proposal: WorkProposalId,
    message: Option<WorkInstructionOrigin>,
    validity: WorkInstructionValidity,
}

impl crate::WorkInstructionSource for ActionSource {
    fn for_proposal(
        &self,
        _: &WorkOwnerKey,
        _: &str,
        _: &WorkNamespace,
        _: &WorkResponsibilityId,
        _: &WorkDecisionScope,
        _: &InstructionSlot,
    ) -> Option<&Session> {
        None
    }

    fn for_citation(
        &self,
        principal: &WorkOwnerKey,
        realm: &str,
        ns: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
        slot: &InstructionSlot,
    ) -> Option<&Session> {
        (Some(principal) == self.row.host.owner_key()
            && realm == REALM
            && ns == &namespace()
            && responsibility == &self.row.seated.responsibility
            && proposal == &self.proposal
            && slot == &self.row.slot)
            .then_some(&self.row.session)
    }

    fn original_message(
        &self,
        request: &WorkInstructionOriginRequest<'_>,
    ) -> Option<WorkInstructionOrigin> {
        assert_eq!(request.proposal, Some(&self.proposal));
        self.message.clone()
    }

    fn citation_validity(
        &self,
        request: &WorkInstructionOriginRequest<'_>,
    ) -> WorkInstructionValidity {
        assert_eq!(request.proposal, Some(&self.proposal));
        self.validity
    }
}

async fn decision_digest_for_action_keeps_the_decider_and_omits_prose(kind: StoreKind) {
    use serde_json::json;
    let mut row = OperatorRow::on(kind).await;
    let proposal = row.propose().await;
    row.seated
        .by("reviewer", 1, |id, version| {
            WorkRegisterInput::answer(id, version, proposal.clone(), "PRIVATE ANSWER")
                .with_interpretation(crate::WorkDecisionInterpretation {
                    quote: WORDS.to_owned(),
                    strength: crate::WorkDecisionStrength::Request,
                    certainty: crate::WorkDecisionCertainty::Low,
                    duration: crate::WorkDecisionDuration::Once,
                    context: "PRIVATE INTERPRETATION".into(),
                })
        })
        .await;
    let ruling = row
        .seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(
                id,
                version,
                proposal,
                WorkVerdict::Rejected,
                "PRIVATE RULING",
            )
            .with_reason("PRIVATE REASON")
            .with_exception(WorkRulingException::general("PRIVATE EXCEPTION"))
        })
        .await
        .ruling_id
        .unwrap();

    row.seated.rig.reopen();
    let work = &row.seated.plan.id;
    let topic = WorkDecisionTopic::new("release.cut").unwrap();
    let mut snapshot = row.proposer().readback_for_work(work).await.unwrap();
    let context = snapshot.decision_digest_for_action(work, &topic).unwrap();
    assert!(!context.as_str().contains("PRIVATE"));
    assert!(!context.as_str().contains("Keep the release"));
    let value: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
    assert_eq!(
        value,
        json!({
            "origin": "workgraph_register_snapshot",
            "original_speaker": "unavailable",
            "grants_permission": false,
            "responsibility_id": row.seated.responsibility,
            "work_id": work,
            "topic": topic,
            "matched": 1,
            "rejected": 1,
            "with_exceptions": 1,
            "omitted": 0,
            "operative": [{
                "ruling_id": ruling,
                "inherited_from": null,
                "verdict": WorkVerdict::Rejected,
                "exception_count": 1,
                "decider": actor("chair", 5).record(),
                "grant_at_commit": chair_grant(),
                "proposed_by": row.host.record(),
            }]
        })
    );
    let other = WorkDecisionTopic::new("release").unwrap();
    let empty = snapshot.decision_digest_for_action(work, &other).unwrap();
    let value: serde_json::Value = serde_json::from_str(empty.as_str()).unwrap();
    assert_eq!(value["matched"], 0);
    assert_eq!(value["operative"], json!([]));
    assert_eq!(value["grants_permission"], false);

    // An ambiguous citation cannot name a unique decision.
    snapshot.superseded.push(snapshot.operative[0].clone());
    assert!(snapshot.decision_digest_for_action(work, &topic).is_err());
}

async fn decision_digest_for_action_counts_rejections_beyond_the_byte_limit(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    for _ in 0..6 {
        let proposal = row.propose().await;
        row.approve(&proposal).await;
    }
    let proposal = row.propose().await;
    row.seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(id, version, proposal, WorkVerdict::Rejected, "No cut.")
                .with_exception(WorkRulingException::general("Hotfixes still ship."))
        })
        .await;
    let work = &row.seated.plan.id;
    let topic = WorkDecisionTopic::new("release.cut").unwrap();
    let snapshot = row.proposer().readback_for_work(work).await.unwrap();
    let context = snapshot.decision_digest_for_action(work, &topic).unwrap();
    assert_eq!(
        context,
        snapshot.decision_digest_for_action(work, &topic).unwrap()
    );
    assert!(context.as_str().len() <= 2048);
    let value: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
    let references = value["operative"].as_array().unwrap();
    assert!(!references.is_empty() && references.len() < 7);
    for (reference, row) in references.iter().zip(&snapshot.operative) {
        assert_eq!(reference["ruling_id"], serde_json::json!(row.ruling.id));
        assert_eq!(
            reference["verdict"],
            serde_json::json!(WorkVerdict::Approved)
        );
    }
    assert_eq!(value["matched"], 7);
    assert_eq!(value["omitted"], 7 - references.len());
    assert_eq!(value["rejected"], 1);
    assert_eq!(value["with_exceptions"], 1);

    // Valid identifiers can double in size on the wire. Even the first
    // reference might not fit. Keep its counts and no fragment of it.
    let mut snapshot = snapshot;
    let quoted = "\"".repeat(crate::register::WORK_REGISTER_REF_MAX_BYTES);
    let first = &mut snapshot.operative[0].ruling;
    first.scope = scope(&[&quoted]);
    first.id = WorkRulingId::new(&quoted).unwrap();
    first.grant = WorkDecisionGrant::new(
        WorkGrantRef::new(&quoted).unwrap(),
        WorkGrantSource::host_declaration(&quoted).unwrap(),
    );
    let escaped = WorkDecisionTopic::new(&quoted).unwrap();
    let context = snapshot.decision_digest_for_action(work, &escaped).unwrap();
    assert!(context.as_str().len() <= 2048);
    let value: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
    assert_eq!(value["topic"], quoted);
    assert_eq!(value["operative"], serde_json::json!([]));
    assert_eq!(value["matched"], 1);
    assert_eq!(value["omitted"], 1);
}

async fn operator_instruction_origin_for_action_stays_with_the_host(kind: StoreKind) {
    use WorkInstructionValidity::{Current, Until, Withdrawn};

    let mut row = OperatorRow::on(kind).await;
    let message = row.message();
    let WorkRegisterOutcome::Committed { receipt } = row
        .propose_message(&row.seated.rig.key(), &message)
        .await
        .unwrap()
    else {
        panic!("expected a new proposal");
    };
    row.seated.version = receipt.responsibility_version;
    let proposal = receipt.proposal_id.unwrap();
    let ruling = row.approve(&proposal).await.ruling_id.unwrap();
    row.seated.rig.reopen();
    let row = Arc::new(row);
    let now = row.seated.rig.register.register_time_utc().await.unwrap();
    let deadline = now + chrono::Duration::days(1);
    let host = Arc::new(ActionReader {
        row: row.clone(),
        allowed: Mutex::new(vec![proposal.clone()]),
        during_open: Mutex::new(None),
        evidence: Mutex::new((Some(message.clone()), Until(deadline))),
    });
    let reader = row.proposer().with_instruction_reader(host.clone());
    let session = row.session.id();
    let work = &row.seated.plan.id;
    let topic = WorkDecisionTopic::new("release.cut").unwrap();
    let before = row.seated.rig.steps().await;
    let discover = || {
        reader.cite_current_operator_instruction_for_action_with_origin(
            session, &row.slot, work, &topic,
        )
    };
    let (citation, original) = discover().await.unwrap();
    assert_eq!(original.as_ref(), Some(&message));
    assert_eq!(citation.words(), WORDS);
    assert_eq!(citation.instruction(), &message.instruction);
    assert_eq!(citation.proposed_by(), &row.host.record());
    assert_eq!(citation.approval().decider, actor("chair", 5).record());
    assert_eq!(citation.approval().id, ruling);
    assert_eq!(citation.expires_at(), Some(deadline));
    assert_eq!(
        citation.original_speaker(),
        crate::WorkInstructionSpeaker::Unavailable
    );

    let context = reader
        .current_operator_instruction_context_for_action(session, &row.slot, work, &topic)
        .await
        .unwrap();
    let explicit = reader
        .current_operator_instruction_context(&crate::WorkInstructionContextRequest {
            session,
            slot: &row.slot,
            responsibility: &row.seated.responsibility,
            proposal: &proposal,
            ruling: &ruling,
            work,
            topic: &topic,
        })
        .await
        .unwrap();
    assert_eq!(context, explicit);
    let value: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
    assert_eq!(value["original_speaker"], "unavailable");
    assert_eq!(value["grants_permission"], false);
    assert!(value.get("words").is_none());
    for private in [&message.speaker.id, &message.channel, &message.message_id] {
        assert!(!context.as_str().contains(private));
    }
    assert!(matches!(
        reader
            .cite_current_operator_instruction_for_action_with_origin(
                Session::new().id(),
                &row.slot,
                work,
                &topic
            )
            .await,
        Err(CitationError::Unrelated)
    ));

    // Revocation, expiry and loss of the committed original each close
    // the live read. A previous citation cannot fill the gap.
    *host.evidence.lock().unwrap() = (Some(message.clone()), Withdrawn);
    assert!(matches!(discover().await, Err(CitationError::Withdrawn)));
    *host.evidence.lock().unwrap() = (Some(message), Until(now - chrono::Duration::days(1)));
    assert!(matches!(discover().await, Err(CitationError::Expired)));
    *host.evidence.lock().unwrap() = (None, Current);
    assert!(matches!(discover().await, Err(CitationError::Unrelated)));
    assert_eq!(row.seated.rig.steps().await, before);
}

async fn operator_instruction_context_for_action_requires_one_authorized_approval(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let proposal = row.propose().await;
    let ruling = row.approve(&proposal).await.ruling_id.unwrap();
    row.seated.rig.reopen();
    let row = Arc::new(row);
    let host = Arc::new(ActionReader {
        row: row.clone(),
        allowed: Mutex::new(vec![proposal.clone()]),
        during_open: Mutex::new(None),
        evidence: Mutex::new((Some(row.message()), WorkInstructionValidity::Current)),
    });
    let reader = row.proposer().with_instruction_reader(host.clone());
    let session = row.session.id();
    let work = &row.seated.plan.id;
    let topic = WorkDecisionTopic::new("release.cut").unwrap();
    let before = row.seated.rig.steps().await;
    let discover =
        || reader.current_operator_instruction_context_for_action(session, &row.slot, work, &topic);
    let explicit = reader
        .current_operator_instruction_context(&crate::WorkInstructionContextRequest {
            session,
            slot: &row.slot,
            responsibility: &row.seated.responsibility,
            proposal: &proposal,
            ruling: &ruling,
            work,
            topic: &topic,
        })
        .await
        .unwrap();
    assert_eq!(discover().await.unwrap(), explicit);
    // A later message with the same words cannot backfill an unattributed proposal.
    let (_, original) = reader
        .cite_current_operator_instruction_for_action_with_origin(session, &row.slot, work, &topic)
        .await
        .unwrap();
    assert!(original.is_none());
    let prefix = WorkDecisionTopic::new("release").unwrap();
    assert!(matches!(
        reader
            .current_operator_instruction_context_for_action(session, &row.slot, work, &prefix)
            .await,
        Err(CitationError::NotApproved)
    ));
    assert!(matches!(
        reader
            .current_operator_instruction_context_for_action(
                Session::new().id(),
                &row.slot,
                work,
                &topic
            )
            .await,
        Err(CitationError::Unrelated)
    ));
    host.allowed.lock().unwrap().clear();
    assert!(matches!(discover().await, Err(CitationError::Unavailable)));
    assert!(matches!(
        reader
            .cite_current_operator_instruction_for_action_with_origin(
                session, &row.slot, work, &topic
            )
            .await,
        Err(CitationError::Unavailable)
    ));
    assert_eq!(row.seated.rig.steps().await, before);
}

async fn operator_instruction_context_for_action_rechecks_uniqueness_after_open(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let first = row.propose().await;
    row.approve(&first).await;
    let second = row.propose().await;
    let competing = row.seated.rig.request(WorkRegisterInput::rule(
        row.seated.responsibility.clone(),
        row.seated.version,
        second.clone(),
        WorkVerdict::Approved,
        "Agreed.",
    ));
    let row = Arc::new(row);
    let reader = row
        .proposer()
        .with_instruction_reader(Arc::new(ActionReader {
            row: row.clone(),
            allowed: Mutex::new(vec![first.clone(), second.clone()]),
            during_open: Mutex::new(Some(competing)),
            evidence: Mutex::new((None, WorkInstructionValidity::Current)),
        }));
    let session = row.session.id();
    let work = &row.seated.plan.id;
    let topic = WorkDecisionTopic::new("release.cut").unwrap();
    let discover =
        || reader.current_operator_instruction_context_for_action(session, &row.slot, work, &topic);
    let before = row.seated.rig.steps().await;
    // The first call encounters a second approval while opening its source.
    // On the next call both are already visible. The words are identical.
    assert!(matches!(
        reader
            .cite_current_operator_instruction_for_action_with_origin(
                session, &row.slot, work, &topic
            )
            .await,
        Err(CitationError::NotApproved)
    ));
    assert_eq!(row.seated.rig.steps().await, before + 1);
    assert!(matches!(discover().await, Err(CitationError::NotApproved)));

    let read = reader.readback_for_work(work).await.unwrap();
    assert_eq!(read.operative.len(), 2);
    for proposal in [&first, &second] {
        let ruling = &read
            .operative
            .iter()
            .find(|item| &item.ruling.proposal == proposal)
            .unwrap()
            .ruling
            .id;
        let context = reader
            .current_operator_instruction_context(&crate::WorkInstructionContextRequest {
                session,
                slot: &row.slot,
                responsibility: &row.seated.responsibility,
                proposal,
                ruling,
                work,
                topic: &topic,
            })
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
        assert_eq!(value["proposal_id"], serde_json::json!(proposal));
        assert_eq!(value["ruling_id"], serde_json::json!(ruling));
    }
    assert_eq!(row.seated.rig.steps().await, before + 1);
}

async fn operator_instruction_context_binds_one_action_in_the_source_session(kind: StoreKind) {
    use crate::WorkInstructionContextRequest;
    use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;

    let mut row = OperatorRow::on(kind).await;
    let proposal = row.propose().await;
    let ruling = row.approve(&proposal).await.ruling_id.unwrap();
    let reader = row.proposer();
    let source = Source(&row.session);
    let topic = WorkDecisionTopic::new("release.cut").unwrap();
    let request = WorkInstructionContextRequest {
        session: row.session.id(),
        slot: &row.slot,
        responsibility: &row.seated.responsibility,
        proposal: &proposal,
        ruling: &ruling,
        work: &row.seated.plan.id,
        topic: &topic,
    };
    let before = row.seated.rig.steps().await;
    let context = reader
        .operator_instruction_context(&source, &request)
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "origin": "session_operator_instruction",
            "original_speaker": "unavailable",
            "instruction": row.cite(&proposal).await.unwrap().instruction(),
            "responsibility_id": request.responsibility,
            "proposal_id": proposal,
            "ruling_id": ruling,
            "work_id": request.work,
            "topic": topic,
            "verdict_at_read": "approved",
            "grants_permission": false,
        })
    );
    let mut metadata = RuntimeTurnMetadata::default();
    metadata.request_only_context.push(context);
    let stored = serde_json::to_value(&metadata).unwrap();
    assert!(stored.get("request_only_context").is_none());
    assert!(!stored.to_string().contains(ruling.as_str()));

    let other = Session::new();
    for mismatch in [
        WorkInstructionContextRequest {
            session: other.id(),
            ..request
        },
        WorkInstructionContextRequest {
            ruling: &WorkRulingId::generated(),
            ..request
        },
        WorkInstructionContextRequest {
            work: &WorkItemId::generated(),
            ..request
        },
        WorkInstructionContextRequest {
            topic: &WorkDecisionTopic::new("release.publish").unwrap(),
            ..request
        },
    ] {
        assert!(matches!(
            reader
                .operator_instruction_context(&source, &mismatch)
                .await,
            Err(CitationError::Unrelated)
        ));
    }
    assert_eq!(before, row.seated.rig.steps().await);
}

async fn operator_instruction_citation_requires_the_same_current_source(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let proposal = row.propose().await;
    row.approve(&proposal).await;
    let reader = row.proposer();
    let owner = &row.seated.responsibility;
    let before = row.seated.rig.steps().await;
    let mut other = Session::new();
    other.append_system_message(WORDS);
    assert!(matches!(
        reader
            .cite_operator_instruction(&Source(&other), &row.slot, owner, &proposal)
            .await,
        Err(CitationError::Unavailable)
    ));
    record_words(&mut other, &row.slot, 3);
    apply_words(&mut other);
    assert!(matches!(
        reader
            .cite_operator_instruction(&Source(&other), &row.slot, owner, &proposal)
            .await,
        Err(CitationError::Unrelated)
    ));
    let other_slot = InstructionSlot {
        key: InstructionKey::new("other").unwrap(),
        ..row.slot.clone()
    };
    record_words(&mut row.session, &other_slot, 3);
    row.cite(&proposal).await.unwrap(); // only the other slot is pending
    apply_words(&mut row.session);
    assert!(matches!(
        reader
            .cite_operator_instruction(&Source(&row.session), &other_slot, owner, &proposal)
            .await,
        Err(CitationError::Unrelated)
    ));
    record_words(&mut row.session, &row.slot, 4);
    assert!(matches!(
        row.cite(&proposal).await,
        Err(CitationError::Unavailable)
    ));
    apply_words(&mut row.session);
    assert!(matches!(
        row.cite(&proposal).await,
        Err(CitationError::Unrelated)
    ));
    assert_eq!(before, row.seated.rig.steps().await);

    let replacement = row.propose().await;
    row.approve(&replacement).await;
    drop(reader);
    row.seated.rig.reopen();
    row.cite(&replacement).await.unwrap();
    row.session
        .set_session_instruction(SessionInstructionWrite {
            slot: row.slot.clone(),
            revision: InstructionRevision::new(5).unwrap(),
            change: SessionInstructionChange::Revoke,
        })
        .unwrap();
    assert!(matches!(
        row.cite(&replacement).await,
        Err(CitationError::Unavailable)
    ));
    apply_words(&mut row.session);
    assert!(matches!(
        row.cite(&replacement).await,
        Err(CitationError::Unavailable)
    ));
}

async fn operator_instruction_citation_requires_an_unconditional_operative_ruling(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let first = row.propose().await;
    let previous = row.approve(&first).await.ruling_id.unwrap();
    let replacement = row.propose().await;
    // The existing approval on the same source does not decide a new proposal.
    assert!(matches!(
        row.cite(&replacement).await,
        Err(CitationError::NotApproved)
    ));
    row.seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(
                id,
                version,
                replacement.clone(),
                WorkVerdict::Rejected,
                "Approved in the minutes.",
            )
            .superseding(previous)
        })
        .await;
    for proposal in [&first, &replacement] {
        assert!(matches!(
            row.cite(proposal).await,
            Err(CitationError::NotApproved)
        ));
    }
    let qualified = row.propose().await;
    row.seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(
                id,
                version,
                qualified.clone(),
                WorkVerdict::Approved,
                "Agreed.",
            )
            .with_exception(WorkRulingException::general("Not on a holiday."))
        })
        .await;
    assert!(matches!(
        row.cite(&qualified).await,
        Err(CitationError::NotApproved)
    ));
}

async fn operator_instruction_citation_separates_proposal_kinds_and_retries(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let id = row.seated.responsibility.clone();
    let proposer = row.proposer();
    let version = row.seated.version;
    let before = row.seated.rig.steps().await;
    let key = row.seated.rig.key();
    let receipt = row.propose_as(&row.host.clone(), key.clone()).await;
    let plain = WorkRegisterRequest::new(
        key.clone(),
        WorkRegisterInput::propose(id.clone(), version, scope(&["release.cut"]), WORDS),
    );
    assert!(matches!(
        proposer.input(plain).await.unwrap(),
        WorkRegisterOutcome::Conflict { .. }
    ));
    let replay = proposer
        .propose_operator_instruction(
            key.clone(),
            id.clone(),
            version,
            scope(&["release.cut"]),
            &Source(&row.session),
            &row.slot,
        )
        .await
        .unwrap();
    assert_eq!(
        replay,
        WorkRegisterOutcome::Replayed {
            receipt: receipt.clone()
        }
    );
    let mut other = Session::new();
    record_words(&mut other, &row.slot, 3);
    apply_words(&mut other);
    assert!(matches!(
        proposer
            .propose_operator_instruction(
                key,
                id.clone(),
                version,
                scope(&["release.cut"]),
                &Source(&other),
                &row.slot,
            )
            .await
            .unwrap(),
        WorkRegisterOutcome::Conflict { .. }
    ));
    assert_eq!(before + 1, row.seated.rig.steps().await);

    // A plain proposal by the very same principal wins before the store
    // receives the typed one. Neither the late key hit nor retry may replay it.
    let version = row.seated.version;
    let winner = row.seated.rig.request(WorkRegisterInput::propose(
        id.clone(),
        version,
        scope(&["release.cut"]),
        WORDS,
    ));
    let race = row
        .seated
        .rig
        .interleaved(
            Some(RegisterCommitChange::CompetingInput(Box::new((
                proposer.clone(),
                winner.clone(),
            )))),
            None,
        )
        .bound_to(row.host.clone());
    for contender in [&race, &proposer] {
        assert!(matches!(
            contender
                .propose_operator_instruction(
                    winner.key.clone(),
                    id.clone(),
                    version,
                    scope(&["release.cut"]),
                    &Source(&row.session),
                    &row.slot,
                )
                .await
                .unwrap(),
            WorkRegisterOutcome::Conflict { .. }
        ));
    }
    let WorkRegisterOutcome::Replayed { receipt: plain } = proposer.input(winner).await.unwrap()
    else {
        panic!("the plain proposal should be the recorded winner");
    };
    assert_eq!(before + 2, row.seated.rig.steps().await);
    row.seated.version = plain.responsibility_version;
    let plain = plain.proposal_id.unwrap();
    row.approve(&plain).await;
    assert!(matches!(
        row.cite(&plain).await,
        Err(CitationError::Unrelated)
    ));
    let typed = receipt.proposal_id.unwrap();
    row.approve(&typed).await;
    row.cite(&typed).await.unwrap();
    assert!(matches!(
        row.cite(&WorkProposalId::generated()).await,
        Err(CitationError::Unrelated)
    ));
}

async fn operator_instruction_citation_keeps_the_recorded_principals_distinct(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let other = WorkOwnerKey::principal("copy-office").unwrap();
    let second = WorkActor::host_principal(other.clone()).unwrap();
    row.seated
        .liaison(|id, version| {
            WorkRegisterInput::name(
                id,
                version,
                WorkOrderDesignation::local(other),
                WorkParticipantRole::Consulted,
            )
        })
        .await;
    let key = row.seated.rig.key();
    let one = row
        .propose_as(&row.host.clone(), key.clone())
        .await
        .proposal_id
        .unwrap();
    let ruling = row.approve(&one).await.ruling_id.unwrap();
    let two = row.propose_as(&second, key).await.proposal_id.unwrap();
    assert_ne!(one, two);
    assert!(matches!(
        row.cite(&two).await,
        Err(CitationError::NotApproved)
    ));
    let other_ruling = row.approve(&two).await.ruling_id.unwrap();
    row.seated.rig.reopen();
    let rig = &row.seated.rig;
    let before = rig.steps().await;
    for (reader, id, proposer, decision) in [
        (&second, &one, &row.host, ruling),
        (&row.host, &two, &second, other_ruling),
    ] {
        let citation = rig
            .unbound()
            .bound_to(reader.clone())
            .cite_operator_instruction(
                &Source(&row.session),
                &row.slot,
                &row.seated.responsibility,
                id,
            )
            .await
            .unwrap();
        assert_eq!(citation.proposed_by(), &proposer.record());
        assert_eq!(
            citation.original_speaker(),
            crate::WorkInstructionSpeaker::Unavailable
        );
        assert_eq!(citation.approval().decider, actor("chair", 5).record());
        assert_eq!(citation.approval().id, decision);
        assert_eq!(&citation.approval().proposal, id);
        assert_eq!(citation.words(), WORDS);
    }
    assert_eq!(before, rig.steps().await);
}

async fn operator_instruction_citation_limits_the_commitment_to_one_proposal(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let receipt = row
        .propose_as(&row.host.clone(), row.seated.rig.key())
        .await;
    let id = receipt.proposal_id.as_ref().unwrap();
    // The same proposer can also answer. Neither answer nor ruling is the
    // admission, though both carry the same proposal ID.
    let answer = committed(
        row.proposer()
            .input(row.seated.rig.request(WorkRegisterInput::answer(
                row.seated.responsibility.clone(),
                row.seated.version,
                id.clone(),
                "My reading.",
            )))
            .await,
    );
    row.seated.version = answer.responsibility_version;
    row.approve(id).await;
    row.seated.rig.reopen();
    let store = &row.seated.rig.register;
    let ns = namespace();
    let owner = &row.seated.responsibility;
    let proposer = row.host.party();
    let actual = store
        .proposal_commitment(REALM, &ns, proposer, owner, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        actual.responsibility_version,
        receipt.responsibility_version
    );
    assert_eq!(actual.request_digest, receipt.identity.request_digest);
    let other_namespace = WorkNamespace::new("other").unwrap();
    let other_party = WorkActor::host_principal(WorkOwnerKey::principal("other").unwrap()).unwrap();
    let other_owner = WorkResponsibilityId::generated();
    let other_id = WorkProposalId::generated();
    for (realm, namespace, party, responsibility, proposal) in [
        ("other-realm", &ns, proposer, owner, id),
        (REALM, &other_namespace, proposer, owner, id),
        (REALM, &ns, other_party.party(), owner, id),
        (REALM, &ns, proposer, &other_owner, id),
        (REALM, &ns, proposer, owner, &other_id),
    ] {
        assert_eq!(
            store
                .proposal_commitment(realm, namespace, party, responsibility, proposal)
                .await
                .unwrap(),
            None
        );
    }
    let citation = row.cite(id).await.unwrap();
    assert_eq!(citation.words(), WORDS);
    assert_eq!(citation.answers()[0].text, "My reading.");
}

async fn operator_instruction_citation_rechecks_visibility_after_admission_read(kind: StoreKind) {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    let mut row = OperatorRow::on(kind).await;
    let proposal = row.propose().await;
    row.approve(&proposal).await;
    row.seated.rig.reopen();
    let rig = &row.seated.rig;
    rig.graph.opt_into_named_audiences().await.unwrap();
    let audience = WorkAudience::new("migration-review").unwrap();
    let owner = &row.seated.responsibility;
    let steps = rig.steps().await;
    let outside = WorkGraphAudienceGrant::outside_every_audience();
    let expected = row
        .proposer()
        .for_item_reader(&outside)
        .cite_operator_instruction(&Source(&row.session), &row.slot, owner, &proposal)
        .await
        .unwrap();
    // Only the delegation's audience changes. The principal, role, own work,
    // register version, instruction, admission and ruling all stay the same.
    let change =
        RegisterCommitChange::SetAudience(row.seated.migration.id.clone(), audience.clone());
    let reader = rig
        .interleaved(Some(change), None)
        .bound_to(row.host.clone());
    for service in [reader, row.proposer()] {
        assert!(matches!(
            service
                .for_item_reader(&outside)
                .cite_operator_instruction(&Source(&row.session), &row.slot, owner, &proposal)
                .await,
            Err(CitationError::Register(WorkRegisterError::Refused(
                WorkRegisterRefusal::ResponsibilityNotFound
            )))
        ));
    }
    let inside = WorkGraphAudienceGrant::member_of([audience]);
    assert_eq!(
        row.proposer()
            .for_item_reader(&inside)
            .cite_operator_instruction(&Source(&row.session), &row.slot, owner, &proposal)
            .await
            .unwrap(),
        expected
    );
    assert_eq!(rig.steps().await, steps);
}

async fn operator_instruction_citation_never_substitutes_a_paraphrase(kind: StoreKind) {
    const PARAPHRASE: &str = "Preserve the wording and verify the labels.";
    let mut row = OperatorRow::on(kind).await;
    let original = row.propose().await;
    row.seated
        .by("reviewer", 1, |id, version| {
            WorkRegisterInput::answer(id, version, original.clone(), PARAPHRASE)
        })
        .await;
    row.seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(
                id,
                version,
                original.clone(),
                WorkVerdict::Approved,
                PARAPHRASE,
            )
        })
        .await;
    row.seated.rig.reopen();
    let citation = row.cite(&original).await.unwrap();
    assert_eq!(citation.words(), WORDS);
    assert_eq!(citation.answers()[0].text, PARAPHRASE);
    assert_eq!(citation.approval().statement, PARAPHRASE);
    // Even when both participant and decider used these exact words, the
    // approval was for the earlier operator record, not this replacement.
    row.session
        .set_session_instruction(SessionInstructionWrite {
            slot: row.slot.clone(),
            revision: InstructionRevision::new(4).unwrap(),
            change: SessionInstructionChange::Activate {
                body: PARAPHRASE.to_owned(),
                content_sha256: None,
            },
        })
        .unwrap();
    assert!(matches!(
        row.cite(&original).await,
        Err(CitationError::Unavailable)
    ));
    apply_words(&mut row.session);
    assert!(matches!(
        row.cite(&original).await,
        Err(CitationError::Unrelated)
    ));
    let replacement = row.propose().await;
    assert!(matches!(
        row.cite(&replacement).await,
        Err(CitationError::NotApproved)
    ));
    row.approve(&replacement).await;
    row.seated.rig.reopen();
    assert_eq!(row.cite(&replacement).await.unwrap().words(), PARAPHRASE);
    assert!(matches!(
        row.cite(&original).await,
        Err(CitationError::Unrelated)
    ));
}

async fn operator_instruction_citation_requires_principal_and_current_reader(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let before = row.seated.rig.steps().await;
    let mut pending = Session::new();
    record_words(&mut pending, &row.slot, 3);
    let key = row.seated.rig.key();
    let id = &row.seated.responsibility;
    assert!(matches!(
        row.seated
            .rig
            .as_actor("liaison", 3)
            .propose_operator_instruction(
                key.clone(),
                id.clone(),
                row.seated.version,
                scope(&["release.cut"]),
                &Source(&row.session),
                &row.slot,
            )
            .await,
        Err(CitationError::HostPrincipalRequired)
    ));
    assert!(matches!(
        row.proposer()
            .propose_operator_instruction(
                key.clone(),
                id.clone(),
                row.seated.version,
                scope(&["release.cut"]),
                &Source(&pending),
                &row.slot,
            )
            .await,
        Err(CitationError::Unavailable)
    ));
    for caller in [&party("liaison", 3), row.host.party()] {
        assert!(
            row.seated
                .rig
                .register
                .register_input(REALM, &namespace(), caller, &key)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(before, row.seated.rig.steps().await);
    let proposal = row.propose().await;
    row.approve(&proposal).await;
    let rig = &row.seated.rig;
    let owner = &row.seated.responsibility;
    let other = rig
        .held_item(row.host.party().owner_key().unwrap(), "other plan")
        .await;
    let different = committed(
        row.proposer()
            .input(rig.request(WorkRegisterInput::open(other.id)))
            .await,
    )
    .responsibility_id;
    let before = rig.steps().await;
    row.proposer().readback(&different).await.unwrap();
    assert!(matches!(
        row.proposer()
            .cite_operator_instruction(&Source(&row.session), &row.slot, &different, &proposal)
            .await,
        Err(CitationError::Unrelated)
    ));
    assert!(matches!(
        rig.as_actor("liaison", 3)
            .cite_operator_instruction(&Source(&row.session), &row.slot, owner, &proposal)
            .await,
        Err(CitationError::HostPrincipalRequired)
    ));
    // The service-bound source path checks identity before any source lookup.
    assert!(matches!(
        rig.as_actor("liaison", 3)
            .cite_current_operator_instruction_with_origin(&row.slot, owner, &proposal)
            .await,
        Err(CitationError::HostPrincipalRequired)
    ));
    assert!(matches!(
        row.proposer()
            .cite_current_operator_instruction_with_origin(&row.slot, owner, &proposal)
            .await,
        Err(CitationError::Unavailable)
    ));
    let outsider =
        WorkActor::host_principal(WorkOwnerKey::principal("another-office").unwrap()).unwrap();
    assert!(matches!(
        rig.unbound()
            .bound_to(outsider)
            .cite_operator_instruction(&Source(&row.session), &row.slot, owner, &proposal)
            .await,
        Err(CitationError::Register(WorkRegisterError::Refused(
            WorkRegisterRefusal::ResponsibilityNotFound
        )))
    ));
    assert_eq!(before, rig.steps().await);

    let change = rig.request(WorkRegisterInput::propose(
        owner.clone(),
        row.seated.version,
        scope(&["release.cut"]),
        "Another question",
    ));
    let moved = rig
        .interleaved(
            None,
            Some(RegisterReadChange::Submit(Box::new((
                row.proposer(),
                change,
            )))),
        )
        .bound_to(row.host.clone());
    assert!(matches!(
        moved
            .cite_operator_instruction(&Source(&row.session), &row.slot, owner, &proposal)
            .await,
        Err(CitationError::Register(WorkRegisterError::Graph(
            WorkGraphError::Conflict(_)
        )))
    ));
    assert_eq!(before + 1, rig.steps().await);
    row.cite(&proposal).await.unwrap();
}

/// The first row of the register: (a) a consulted and an informed
/// participant are told and can answer, and cannot decide; only the
/// decider the host bound rules, and only within its scope; (b) a ruling
/// that replaces another leaves it in the register as it was ruled; (c) a
/// member the host seats later on the same responsibility finds the
/// operative verdict and its exceptions from the register alone, and a
/// later seat of the same name that the host did not seat on it finds
/// nothing.
async fn a_consulted_voice_does_not_rule_a_replaced_ruling_stays_and_a_successor_reads_what_stands(
    kind: StoreKind,
) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let plan = seated.plan.id.clone();
    let migration = seated.migration.id.clone();
    let both = vec![plan.clone(), migration.clone()];

    // The register as the liaison built it: the parent kept, the child under
    // it, the two voices, the decider with the grant the host answered.
    let read = seated
        .rig
        .as_actor("liaison", 3)
        .readback(&id)
        .await
        .unwrap();
    assert_eq!(read.reader_role, WorkRegisterRole::Responsible);
    assert_eq!(read.responsibility.responsible, party("liaison", 3));
    assert_eq!(read.responsibility.parent, None);
    assert_eq!(read.delegated.len(), 1);
    assert_eq!(read.delegated[0].work, migration);
    assert_eq!(read.delegated[0].responsible, party("worker", 4));
    let child = seated
        .rig
        .as_actor("worker", 4)
        .readback_for_work(&migration)
        .await
        .unwrap();
    assert_eq!(child.responsibility.parent, Some(id.clone()));
    assert_eq!(
        child
            .responsibility
            .delegated_by
            .as_ref()
            .map(|by| by.party.clone()),
        Some(party("liaison", 3))
    );
    let decider = read.responsibility.decider.clone().unwrap();
    assert_eq!(decider.party, party("chair", 5));
    assert_eq!(decider.scope, scope(&["release.cut", "release.scope"]));
    assert_eq!(decider.grant, chair_grant());

    // A party the host gives no grant is not recorded as the decider.
    assert_eq!(
        seated
            .refused(
                "liaison",
                3,
                WorkRegisterInput::bind_decider(
                    id.clone(),
                    seated.version,
                    to("reviewer"),
                    scope(&["release.cut"]),
                ),
            )
            .await,
        WorkRegisterRefusal::AuthorityNotLive
    );

    // A proposal; the consulted and the informed participant answer it.
    let affects = both.clone();
    let first = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
                .affecting(affects)
        })
        .await
        .proposal_id
        .unwrap();
    let proposal = first.clone();
    seated
        .by("reviewer", 1, |id, version| {
            WorkRegisterInput::answer(id, version, proposal, "The migration is not ready.")
        })
        .await;
    let proposal = first.clone();
    seated
        .by("analyst", 7, |id, version| {
            WorkRegisterInput::answer(id, version, proposal, "Noted for the forecast.")
        })
        .await;

    // (a) Neither of them rules, and neither does the responsible party:
    // each is refused by name of the reason, nothing is written, and the
    // host is not even asked about a grant.
    let grant_asks = seated.rig.host.grant_asks();
    for (name, generation) in [("reviewer", 1), ("analyst", 7), ("liaison", 3)] {
        assert_eq!(
            seated
                .refused(
                    name,
                    generation,
                    WorkRegisterInput::rule(
                        id.clone(),
                        seated.version,
                        first.clone(),
                        WorkVerdict::Approved,
                        "Cut on Friday.",
                    ),
                )
                .await,
            WorkRegisterRefusal::NotTheDecider,
            "{name} is not the decider"
        );
    }
    assert_eq!(seated.rig.host.grant_asks(), grant_asks);
    // A party that takes no part is answered as if there were nothing.
    assert_eq!(
        seated
            .refused(
                "outsider",
                2,
                WorkRegisterInput::rule(
                    id.clone(),
                    seated.version,
                    first.clone(),
                    WorkVerdict::Approved,
                    "Cut on Friday.",
                ),
            )
            .await,
        WorkRegisterRefusal::ResponsibilityNotFound
    );

    // The host renews the chair's grant: another grant than the one the
    // decider was bound on. A ruling rests on the grant the host answers
    // at the ruling, never on a copy of the binding's.
    seated.rig.host.revoke_grants();
    seated.rig.host.grant_as(
        party("chair", 5),
        &plan,
        scope(&["release.cut", "release.scope"]),
        renewed_grant(),
    );

    // The decider rules. The ruling names its decider, the grant it rests
    // on and that grant's source, its scope and the work it affects.
    let proposal = first.clone();
    let about = migration.clone();
    let ruled = seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(
                id,
                version,
                proposal,
                WorkVerdict::Approved,
                "Cut on Friday.",
            )
            .with_exception(WorkRulingException::about(
                about,
                "The migration ships a week later.",
            ))
        })
        .await;
    assert_eq!(ruled.step, WorkRegisterStep::Rule);
    let first_ruling = ruled.ruling_id.clone().unwrap();
    let as_ruled = seated
        .rig
        .register
        .ruling(REALM, &namespace(), &first_ruling)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(as_ruled.decider.party, party("chair", 5));
    assert_eq!(as_ruled.decider.source, WorkActorSource::MobMember);
    assert_eq!(as_ruled.grant, renewed_grant());
    assert_eq!(
        as_ruled.grant.source,
        WorkGrantSource::principal(WorkOwnerKey::principal("release-office").unwrap())
    );
    // The binding keeps the grant it was recorded with.
    assert_eq!(
        seated.stored().await.decider.map(|binding| binding.grant),
        Some(chair_grant())
    );
    assert_eq!(as_ruled.scope, scope(&["release.cut"]));
    assert_eq!(as_ruled.affects, both);
    assert_eq!(as_ruled.verdict, WorkVerdict::Approved);
    assert_eq!(as_ruled.supersedes, None);
    assert_eq!(as_ruled.state, WorkRulingState::Operative);
    // The commit ran inside the host's hold of exactly that grant.
    assert_eq!(
        seated.rig.host.last_held(),
        vec![WorkRegisterHostAnswer::Grant {
            party: party("chair", 5),
            work: plan.clone(),
            scope: scope(&["release.cut"]),
            grant: renewed_grant(),
        }]
    );

    // The decider's right ends at its scope: a proposal about another
    // topic is not its to rule on.
    let outside = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["budget"]), "Double the budget?")
        })
        .await
        .proposal_id
        .unwrap();
    assert_eq!(
        seated
            .refused(
                "chair",
                5,
                WorkRegisterInput::rule(
                    id.clone(),
                    seated.version,
                    outside,
                    WorkVerdict::Approved,
                    "Doubled.",
                ),
            )
            .await,
        WorkRegisterRefusal::OutsideDeciderScope
    );

    // (b) A second ruling replaces the first. The first stays in the
    // register exactly as it was ruled, marked with what replaced it.
    let affects = both.clone();
    let second = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(
                id,
                version,
                scope(&["release.cut"]),
                "The migration slipped. Still Friday?",
            )
            .affecting(affects)
        })
        .await
        .proposal_id
        .unwrap();
    let replaced = first_ruling.clone();
    let reruled = seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(
                id,
                version,
                second,
                WorkVerdict::Rejected,
                "No cut this week.",
            )
            .with_exception(WorkRulingException::general("Hotfixes still ship."))
            .superseding(replaced)
        })
        .await;
    let second_ruling = reruled.ruling_id.clone().unwrap();
    assert_eq!(reruled.supersedes, Some(first_ruling.clone()));
    let kept = seated
        .rig
        .register
        .ruling(REALM, &namespace(), &first_ruling)
        .await
        .unwrap()
        .unwrap();
    let mut expected = as_ruled.clone();
    expected.state = WorkRulingState::Superseded;
    expected.superseded_by = Some(second_ruling.clone());
    assert_eq!(
        kept, expected,
        "the replaced ruling is kept as it was ruled"
    );
    // A superseded ruling is not replaced a second time.
    let again = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "And now?")
        })
        .await
        .proposal_id
        .unwrap();
    assert_eq!(
        seated
            .refused(
                "chair",
                5,
                WorkRegisterInput::rule(
                    id.clone(),
                    seated.version,
                    again,
                    WorkVerdict::Approved,
                    "Friday after all.",
                )
                .superseding(first_ruling.clone()),
            )
            .await,
        WorkRegisterRefusal::RulingNotOperative
    );

    // (c) The liaison's seat ends and a member is seated later. A later seat
    // of the same name is nobody here until the host says it succeeds.
    for generation in [8, 9] {
        let later = seated.rig.as_actor("liaison", generation);
        assert_eq!(
            refusal(later.readback(&id).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
        assert_eq!(
            seated
                .refused(
                    "liaison",
                    generation,
                    WorkRegisterInput::take_over(plan.clone(), seated.version),
                )
                .await,
            WorkRegisterRefusal::NotTheSuccessor
        );
    }
    // The host seats generation 9 on the responsibility, and only it.
    seated.rig.host.seat("liaison", 9);
    seated
        .rig
        .host
        .succeed(&plan, party("liaison", 3), party("liaison", 9));
    let work = plan.clone();
    let taken = seated
        .by("liaison", 9, |_, version| {
            WorkRegisterInput::take_over(work, version)
        })
        .await;
    assert_eq!(taken.step, WorkRegisterStep::TakeOver);
    assert_eq!(taken.responsibility_id, id);
    assert_eq!(
        seated
            .refused(
                "liaison",
                8,
                WorkRegisterInput::take_over(plan.clone(), seated.version),
            )
            .await,
        WorkRegisterRefusal::NotTheSuccessor
    );
    assert_eq!(
        refusal(seated.rig.as_actor("liaison", 8).readback(&id).await),
        WorkRegisterRefusal::ResponsibilityNotFound
    );

    // The successor reads what stands from the register alone: it was in
    // none of the inputs above.
    let found = seated
        .rig
        .as_actor("liaison", 9)
        .readback_for_work(&plan)
        .await
        .unwrap();
    assert_eq!(found.reader_role, WorkRegisterRole::Responsible);
    assert_eq!(found.responsibility.responsible, party("liaison", 9));
    assert_eq!(
        found
            .responsibility
            .predecessors
            .iter()
            .map(|tenure| tenure.party.clone())
            .collect::<Vec<_>>(),
        vec![party("liaison", 3)]
    );
    assert_eq!(found.operative.len(), 1, "one ruling stands");
    let operative = &found.operative[0].ruling;
    assert_eq!(operative.id, second_ruling);
    assert_eq!(operative.verdict, WorkVerdict::Rejected);
    assert_eq!(operative.statement, "No cut this week.");
    assert_eq!(operative.supersedes, Some(first_ruling.clone()));
    assert_eq!(operative.decider.party, party("chair", 5));
    assert_eq!(operative.grant, renewed_grant());
    assert_eq!(
        found
            .operative_exceptions()
            .map(|(ruling, exception)| (ruling.clone(), exception.clone()))
            .collect::<Vec<_>>(),
        vec![(
            second_ruling.clone(),
            WorkRulingException::general("Hotfixes still ship.")
        )]
    );
    assert_eq!(found.superseded.len(), 1);
    assert_eq!(found.superseded[0].ruling, expected);
    assert_eq!(found.ruling_by_id(&first_ruling), found.superseded.first());
    assert_eq!(found.ruling_by_id(&second_ruling), found.operative.first());
    assert_eq!(found.delegated.len(), 1);
    assert_eq!(found.delegated[0].work, migration);
    assert_eq!(
        found.responsibility.decider.as_ref().map(|d| &d.party),
        Some(&party("chair", 5))
    );
    // Every proposal is there with its state and its answers, in order.
    assert_eq!(
        found
            .proposals
            .iter()
            .map(|proposal| (proposal.state, proposal.answers.len()))
            .collect::<Vec<_>>(),
        vec![
            (WorkProposalState::Ruled, 2),
            (WorkProposalState::Open, 0),
            (WorkProposalState::Ruled, 0),
            (WorkProposalState::Open, 0),
        ]
    );
    assert_eq!(
        found.proposals[0]
            .answers
            .iter()
            .map(|answer| (answer.by.party.clone(), answer.role))
            .collect::<Vec<_>>(),
        vec![
            (party("reviewer", 1), WorkRegisterRole::Consulted),
            (party("analyst", 7), WorkRegisterRole::Informed),
        ]
    );

    // The earlier seat takes no part any more.
    assert_eq!(
        refusal(seated.rig.as_actor("liaison", 3).readback(&id).await),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    // The delegated child kept its parent through all of it, and its
    // holder finds the ruling that stands for its work, with the one it
    // replaced.
    let child = seated
        .rig
        .as_actor("worker", 4)
        .readback_for_work(&migration)
        .await
        .unwrap();
    assert_eq!(child.responsibility.parent, Some(id.clone()));
    assert_eq!(
        child
            .operative
            .iter()
            .map(|read| (read.ruling.id.clone(), read.inherited_from.clone()))
            .collect::<Vec<_>>(),
        vec![(second_ruling, Some(id.clone()))]
    );
    assert_eq!(
        child
            .superseded
            .iter()
            .map(|read| (read.ruling.id.clone(), read.inherited_from.clone()))
            .collect::<Vec<_>>(),
        vec![(first_ruling, Some(id))]
    );
}

async fn ruling_by_id_keeps_the_original_decider_after_replacement(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let work = seated.migration.id.clone();
    let cut = || scope(&["release.cut"]);
    let propose = |id, version| {
        WorkRegisterInput::propose(id, version, cut(), "Ship the migration?")
            .affecting(vec![work.clone()])
    };
    let first = seated.liaison(propose).await.proposal_id.unwrap();
    // A principal issued the grant after binding. The agent made the decision.
    seated.rig.host.revoke_grants();
    seated
        .rig
        .host
        .grant_as(party("chair", 5), &seated.plan.id, cut(), renewed_grant());
    let exception = WorkRulingException::about(work.clone(), "Hotfixes still ship.");
    let statement = "Wait for the migration.\nCheck again on Friday.";
    let original = seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(id, version, first, WorkVerdict::Rejected, statement)
                .with_exception(exception.clone())
        })
        .await
        .ruling_id
        .unwrap();

    seated.rig.host.revoke_grants();
    seated.rig.host.seat("chair", 6);
    seated
        .rig
        .host
        .grant(party("chair", 6), &seated.plan.id, cut());
    seated
        .liaison(|id, version| WorkRegisterInput::bind_decider(id, version, to("chair"), cut()))
        .await;
    let second = seated.liaison(propose).await.proposal_id.unwrap();
    let replacement = seated
        .by("chair", 6, |id, version| {
            WorkRegisterInput::rule(id, version, second, WorkVerdict::Approved, "Ship now.")
                .superseding(original.clone())
        })
        .await
        .ruling_id
        .unwrap();

    seated.rig.host.revoke_grants();
    seated.rig.reopen();
    let mut parent = seated
        .rig
        .as_actor("liaison", 3)
        .readback(&seated.responsibility)
        .await
        .unwrap();
    let trace = parent.decision_trace_by_id(&original).unwrap();
    assert_eq!(trace.decision.ruling.decider, actor("chair", 5).record());
    assert_eq!(trace.decision.ruling.grant, renewed_grant());
    assert_eq!(trace.proposal.unwrap().ruling.as_ref(), Some(&original));
    let proposal = trace.proposal.unwrap().clone();
    let assert_unlinked = |read: &crate::WorkRegisterReadback| {
        let trace = read.decision_trace_by_id(&original).unwrap();
        assert_eq!(trace.decision.ruling.id, original);
        assert_eq!(trace.proposal, None);
    };
    parent.proposals.push(proposal.clone());
    assert_unlinked(&parent);
    parent.proposals.pop();
    parent.proposals[0].ruling = Some(replacement.clone());
    assert_unlinked(&parent);
    parent.proposals[0] = proposal.clone();
    parent.proposals[0].responsibility = WorkResponsibilityId::generated();
    assert_unlinked(&parent);
    parent.proposals[0] = proposal;
    parent.proposals[0].state = WorkProposalState::Open;
    assert_unlinked(&parent);

    let mut child = seated
        .rig
        .as_actor("worker", 4)
        .readback_for_work(&work)
        .await
        .unwrap();
    assert_unlinked(&child);
    assert!(
        child
            .decision_trace_by_id(&WorkRulingId::generated())
            .is_none()
    );
    let old = child.ruling_by_id(&original).unwrap();
    assert_eq!(old.inherited_from, Some(seated.responsibility));
    assert_eq!(old.ruling.state, WorkRulingState::Superseded);
    assert_eq!(old.ruling.superseded_by.as_ref(), Some(&replacement));
    assert_eq!(old.ruling.decider, actor("chair", 5).record());
    assert_eq!(old.ruling.grant, renewed_grant());
    assert_eq!(old.ruling.verdict, WorkVerdict::Rejected);
    assert_eq!(old.ruling.statement, statement);
    assert_eq!(old.ruling.exceptions, [exception]);
    let current = child.ruling_by_id(&replacement).unwrap();
    assert_eq!(current.ruling.decider, actor("chair", 6).record());
    assert_eq!(current.ruling.supersedes.as_ref(), Some(&original));
    assert_eq!(child.ruling_by_id(&WorkRulingId::generated()), None);

    // A malformed snapshot cannot resolve a repeated id, even across lists.
    child.operative.push(child.superseded[0].clone());
    assert!(child.decision_trace_by_id(&original).is_none());
    assert_eq!(child.ruling_by_id(&original), None);
    assert_eq!(child.ruling_by_id(&replacement), child.operative.first());
    child.superseded.push(child.operative.pop().unwrap());
    assert_eq!(child.ruling_by_id(&original), None);
}

/// A ruling stands on the grant as the host holds it at the commit: a
/// grant withdrawn before the question, or between the question and the
/// commit, writes nothing.
async fn a_ruling_is_written_only_while_the_host_still_gives_the_grant(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let proposal = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
        })
        .await
        .proposal_id
        .unwrap();
    let rule = |version| {
        WorkRegisterInput::rule(
            id.clone(),
            version,
            proposal.clone(),
            WorkVerdict::Approved,
            "Cut on Friday.",
        )
    };

    // Withdrawn between the host's answer and the commit.
    seated.rig.host.before_hold(Host::revoke_grants);
    assert_eq!(
        seated.refused("chair", 5, rule(seated.version)).await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    // Withdrawn before the question: the chair is still the recorded
    // decider, and the record alone admits nothing.
    assert_eq!(
        seated.refused("chair", 5, rule(seated.version)).await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    // Granted again, the same input commits.
    seated.rig.host.grant(
        party("chair", 5),
        &seated.plan.id,
        scope(&["release.cut", "release.scope"]),
    );
    let version = seated.version;
    let ruled = seated.by("chair", 5, |_, _| rule(version)).await;
    assert_eq!(ruled.step, WorkRegisterStep::Rule);
}

/// A key is its caller's: the same key with the same input is the first
/// receipt and writes nothing, with another input it is a conflict, and an
/// input made on an earlier version is refused by its version.
async fn a_repeated_key_is_the_first_receipt_and_a_stale_version_is_refused(kind: StoreKind) {
    let seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let liaison = seated.rig.as_actor("liaison", 3);
    let key = seated.rig.key();
    let propose = |question: &str| {
        WorkRegisterInput::propose(
            id.clone(),
            seated.version,
            scope(&["release.cut"]),
            question,
        )
    };
    let first = committed(
        liaison
            .input(WorkRegisterRequest::new(
                key.clone(),
                propose("Cut on Friday?"),
            ))
            .await,
    );
    let steps = seated.rig.steps().await;
    match liaison
        .input(WorkRegisterRequest::new(
            key.clone(),
            propose("Cut on Friday?"),
        ))
        .await
        .unwrap()
    {
        WorkRegisterOutcome::Replayed { receipt } => assert_eq!(receipt, first),
        other => panic!("expected a replay, got {other:?}"),
    }
    match liaison
        .input(WorkRegisterRequest::new(
            key.clone(),
            propose("Cut on Monday?"),
        ))
        .await
        .unwrap()
    {
        WorkRegisterOutcome::Conflict { input_key, step } => {
            assert_eq!(input_key, key);
            assert_eq!(step, WorkRegisterStep::Propose);
        }
        other => panic!("expected a conflict, got {other:?}"),
    }
    // The same key text of another caller is another key.
    assert_eq!(
        seated
            .rig
            .register
            .register_input(REALM, &namespace(), &party("reviewer", 1), &key)
            .await
            .unwrap(),
        None
    );
    assert_eq!(seated.rig.steps().await, steps);
    // The proposal moved the responsibility on: an input made on the
    // version before it is refused, with both versions.
    assert_eq!(
        seated.refused("liaison", 3, propose("And Tuesday?")).await,
        WorkRegisterRefusal::StaleRegisterVersion {
            expected: seated.version,
            current: seated.version + 1,
        }
    );
    // An unbound register admits nothing.
    assert_eq!(
        refusal(
            seated
                .rig
                .unbound()
                .input(seated.rig.request(propose("Anyone?")))
                .await
        ),
        WorkRegisterRefusal::ActorRequired
    );
}

/// A stored proposal that is no state of the ruling lifecycle (ruled, with
/// no ruling) is decided by nobody: an answer and a ruling on it are a
/// fault of the store's content, not an answer about the register, and
/// write nothing.
async fn a_stored_proposal_that_is_no_machine_state_faults_every_input_on_it(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let proposal = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
        })
        .await
        .proposal_id
        .unwrap();
    // Written past the service: the proposal says it was ruled on and
    // names no ruling.
    let mut broken = seated
        .rig
        .register
        .proposal(REALM, &namespace(), &proposal)
        .await
        .unwrap()
        .unwrap();
    broken.state = WorkProposalState::Ruled;
    let mut responsibility = seated
        .rig
        .register
        .responsibility(REALM, &namespace(), &id)
        .await
        .unwrap()
        .unwrap();
    let expected_version = responsibility.version;
    responsibility.version += 1;
    let at = responsibility.updated_at;
    let receipt = WorkRegisterReceipt {
        responsibility_id: id.clone(),
        responsibility_version: responsibility.version,
        step: WorkRegisterStep::Answer,
        child_id: None,
        proposal_id: Some(proposal.clone()),
        ruling_id: None,
        supersedes: None,
        identity: WorkAdmission {
            key: seated.rig.key(),
            request_digest: "v1:sha256:written-past-the-service".to_string(),
        },
        at,
    };
    let event = WorkRegisterEvent {
        seq: 0,
        realm_id: REALM.to_string(),
        namespace: namespace(),
        responsibility_id: id.clone(),
        responsibility_version: responsibility.version,
        step: WorkRegisterStep::Answer,
        actor: actor("liaison", 3).record(),
        proposal_id: Some(proposal.clone()),
        ruling_id: None,
        at,
    };
    let written = seated
        .rig
        .register
        .commit_step(
            WorkRegisterStepCommit {
                caller: party("liaison", 3),
                receipt,
                responsibility,
                expected_version: Some(expected_version),
                held_work: Vec::new(),
                item_reader: None,
                child: None,
                proposal: Some(broken),
                rulings: Vec::new(),
                event,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        written,
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::Committed)
    );
    seated.version += 1;

    let steps = seated.rig.steps().await;
    for (name, generation, input) in [
        (
            "reviewer",
            1,
            WorkRegisterInput::answer(id.clone(), seated.version, proposal.clone(), "Ready."),
        ),
        (
            "chair",
            5,
            WorkRegisterInput::rule(
                id.clone(),
                seated.version,
                proposal.clone(),
                WorkVerdict::Approved,
                "Cut on Friday.",
            ),
        ),
    ] {
        let result = seated
            .rig
            .as_actor(name, generation)
            .input(seated.rig.request(input))
            .await;
        assert!(
            matches!(
                result,
                Err(WorkRegisterError::Graph(WorkGraphError::Store(_)))
            ),
            "{name}: {result:?}"
        );
    }
    assert_eq!(seated.rig.steps().await, steps);

    // A caller that takes no part causes no read of a record it names: it
    // is answered as if there were no responsibility, never with the fault
    // of a record it has no part in.
    for input in [
        WorkRegisterInput::answer(id.clone(), seated.version, proposal.clone(), "Ready."),
        WorkRegisterInput::rule(
            id.clone(),
            seated.version,
            proposal.clone(),
            WorkVerdict::Approved,
            "Cut on Friday.",
        ),
    ] {
        assert_eq!(
            seated.refused("outsider", 2, input).await,
            WorkRegisterRefusal::ResponsibilityNotFound
        );
    }
}

/// The right to rule is the binding's: a responsible party the host also
/// gives the grant is recorded as its own decider and rules, and the
/// participants it named still do not. What it proposes and answers is
/// recorded with the role its readback says it has.
async fn a_responsible_party_the_host_binds_as_decider_rules_and_its_participants_do_not(
    kind: StoreKind,
) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    rig.host
        .grant(party("liaison", 3), &plan.id, scope(&["release.cut"]));
    let liaison = rig.as_actor("liaison", 3);
    let opened = committed(
        liaison
            .input(rig.request(WorkRegisterInput::open(plan.id.clone())))
            .await,
    );
    let id = opened.responsibility_id.clone();
    let named = committed(
        liaison
            .input(rig.request(WorkRegisterInput::name(
                id.clone(),
                opened.responsibility_version,
                to("reviewer"),
                WorkParticipantRole::Consulted,
            )))
            .await,
    );
    let bound = committed(
        liaison
            .input(rig.request(WorkRegisterInput::bind_decider(
                id.clone(),
                named.responsibility_version,
                to("liaison"),
                scope(&["release.cut"]),
            )))
            .await,
    );
    let proposed = committed(
        liaison
            .input(rig.request(WorkRegisterInput::propose(
                id.clone(),
                bound.responsibility_version,
                scope(&["release.cut"]),
                "Cut on Friday?",
            )))
            .await,
    );
    let proposal = proposed.proposal_id.clone().unwrap();
    let answered = committed(
        liaison
            .input(rig.request(WorkRegisterInput::answer(
                id.clone(),
                proposed.responsibility_version,
                proposal.clone(),
                "Ready on my side.",
            )))
            .await,
    );
    let recorded = rig
        .register
        .proposal(REALM, &namespace(), &proposal)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recorded.proposer_role, WorkRegisterRole::Responsible);
    assert_eq!(
        recorded
            .answers
            .iter()
            .map(|answer| answer.role)
            .collect::<Vec<_>>(),
        vec![WorkRegisterRole::Responsible]
    );
    let rule = WorkRegisterInput::rule(
        id.clone(),
        answered.responsibility_version,
        proposal,
        WorkVerdict::Approved,
        "Cut on Friday.",
    );
    assert_eq!(
        refusal(
            rig.as_actor("reviewer", 1)
                .input(rig.request(rule.clone()))
                .await
        ),
        WorkRegisterRefusal::NotTheDecider
    );
    let ruled = committed(liaison.input(rig.request(rule)).await);
    assert_eq!(ruled.step, WorkRegisterStep::Rule);
    let read = liaison.readback(&id).await.unwrap();
    assert_eq!(read.reader_role, WorkRegisterRole::Responsible);
    assert_eq!(read.operative.len(), 1);
    assert_eq!(read.operative[0].ruling.decider.party, party("liaison", 3));
}

/// A replacement decides at least what the ruling it replaces decided: a
/// proposal about fewer topics, or about less of the affected work, does
/// not take that ruling out of force. The holder of delegated work never
/// reads a ruling as replaced by one its own readback does not hold.
async fn a_replacement_covers_the_scope_and_the_work_of_the_ruling_it_replaces(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let plan = seated.plan.id.clone();
    let migration = seated.migration.id.clone();
    let both_topics = || scope(&["release.cut", "release.scope"]);
    let both_work = vec![plan.clone(), migration.clone()];

    let affects = both_work.clone();
    let first = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, both_topics(), "Cut on Friday, as scoped?")
                .affecting(affects)
        })
        .await
        .proposal_id
        .unwrap();
    let ruled = seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(id, version, first, WorkVerdict::Approved, "As scoped.")
        })
        .await
        .ruling_id
        .unwrap();

    // Fewer topics, the same work.
    let affects = both_work.clone();
    let fewer_topics = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Only the cut?")
                .affecting(affects)
        })
        .await
        .proposal_id
        .unwrap();
    // The same topics, less of the work.
    let less_work = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, both_topics(), "Only the plan?")
                .affecting(vec![plan.clone()])
        })
        .await
        .proposal_id
        .unwrap();
    for narrow in [fewer_topics.clone(), less_work] {
        assert_eq!(
            seated
                .refused(
                    "chair",
                    5,
                    WorkRegisterInput::rule(
                        id.clone(),
                        seated.version,
                        narrow,
                        WorkVerdict::Rejected,
                        "Not this week.",
                    )
                    .superseding(ruled.clone()),
                )
                .await,
            WorkRegisterRefusal::ReplacementTooNarrow
        );
    }
    // The first ruling stands, for the delegated work too.
    let child = seated
        .rig
        .as_actor("worker", 4)
        .readback_for_work(&migration)
        .await
        .unwrap();
    assert_eq!(
        child
            .operative
            .iter()
            .map(|read| read.ruling.id.clone())
            .collect::<Vec<_>>(),
        vec![ruled.clone()]
    );
    assert!(child.superseded.is_empty());

    // A replacement about all of it is admitted, and the holder of the
    // delegated work reads both rulings.
    let affects = both_work.clone();
    let whole = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, both_topics(), "Not this week at all?")
                .affecting(affects)
        })
        .await
        .proposal_id
        .unwrap();
    let replaced = ruled.clone();
    let replacement = seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(id, version, whole, WorkVerdict::Rejected, "Not this week.")
                .superseding(replaced)
        })
        .await
        .ruling_id
        .unwrap();
    let child = seated
        .rig
        .as_actor("worker", 4)
        .readback_for_work(&migration)
        .await
        .unwrap();
    assert_eq!(
        child
            .operative
            .iter()
            .map(|read| read.ruling.id.clone())
            .collect::<Vec<_>>(),
        vec![replacement.clone()]
    );
    assert_eq!(
        child
            .superseded
            .iter()
            .map(|read| (read.ruling.id.clone(), read.ruling.superseded_by.clone()))
            .collect::<Vec<_>>(),
        vec![(ruled, Some(replacement))]
    );

    // A narrower ruling can stand alongside the replacement. The worker
    // sees both for the cut, but only the broader one for the scope.
    let exception = WorkRulingException::about(migration.clone(), "Hotfixes still ship.");
    seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(id, version, fewer_topics, WorkVerdict::Rejected, "No cut.")
                .with_exception(exception.clone())
        })
        .await;
    let current = seated
        .rig
        .as_actor("worker", 4)
        .readback_for_work(&migration)
        .await
        .unwrap();
    let cut = WorkDecisionTopic::new("release.cut").unwrap();
    let scope = WorkDecisionTopic::new("release.scope").unwrap();
    assert_eq!(current.operative.len(), 2);
    assert!(
        current
            .operative_for_action(&migration, &cut)
            .eq(current.operative.iter())
    );
    assert!(current.operative_for_action(&migration, &cut).any(|row| {
        row.inherited_from.as_ref() == Some(&id)
            && row.ruling.verdict == WorkVerdict::Rejected
            && row.ruling.exceptions.as_slice() == std::slice::from_ref(&exception)
    }));
    assert!(
        current
            .operative_for_action(&migration, &scope)
            .eq(child.operative.iter())
    );
    let digest = current
        .decision_digest_for_action(&migration, &scope)
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(digest.as_str()).unwrap();
    assert_eq!(value["matched"], 1);
    assert_eq!(
        value["responsibility_id"],
        serde_json::json!(current.responsibility.id)
    );
    let inherited = &value["operative"][0];
    assert_eq!(inherited["inherited_from"], serde_json::json!(id));
    assert_eq!(
        inherited["ruling_id"],
        serde_json::json!(child.operative[0].ruling.id)
    );
    assert!(inherited["proposed_by"].is_null());
    assert!(
        current
            .operative_for_action(&WorkItemId::generated(), &cut)
            .next()
            .is_none()
    );
    assert!(
        current
            .operative_for_action(&migration, &WorkDecisionTopic::new("release").unwrap())
            .next()
            .is_none()
    );
}

/// A responsibility is opened by the seat the host seats NOW. The item is
/// held under the member's key, which names no seat: a seat of that name
/// that the host does not seat (an earlier one, or a later one it has not
/// seated) opens nothing for it, a seat replaced between the host's answer
/// and the commit writes nothing, and the seat that opens is recorded as
/// the responsible party inside the host's hold of exactly that seat. An
/// owner that is no mob member has no seat, asks the host nothing and is
/// held on nothing.
async fn only_the_seat_the_host_seats_now_opens_a_responsibility(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let open = || rig.request(WorkRegisterInput::open(plan.id.clone()));

    // The host seats the liaison in generation 3.
    for generation in [2, 8] {
        assert_eq!(
            refusal(rig.as_actor("liaison", generation).input(open()).await),
            WorkRegisterRefusal::AuthorityNotLive,
            "seat {generation} is not the seat the host seats"
        );
    }
    assert_eq!(rig.steps().await, 0);

    // The seat is replaced between the host's answer and the commit.
    rig.host.before_hold(|host| host.seat("liaison", 9));
    assert_eq!(
        refusal(rig.as_actor("liaison", 3).input(open()).await),
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(rig.steps().await, 0);
    assert_eq!(
        rig.host.last_held(),
        vec![WorkRegisterHostAnswer::Seat {
            key: member("liaison"),
            seat: seat(3),
        }]
    );

    // The host seats generation 9 now: the earlier seat opens nothing, and
    // the seated one opens, held on its own seat.
    assert_eq!(
        refusal(rig.as_actor("liaison", 3).input(open()).await),
        WorkRegisterRefusal::AuthorityNotLive
    );
    let opened = committed(rig.as_actor("liaison", 9).input(open()).await);
    assert_eq!(
        rig.host.last_held(),
        vec![WorkRegisterHostAnswer::Seat {
            key: member("liaison"),
            seat: seat(9),
        }]
    );
    let read = rig
        .as_actor("liaison", 9)
        .readback(&opened.responsibility_id)
        .await
        .unwrap();
    assert_eq!(read.responsibility.responsible, party("liaison", 9));
    assert_eq!(
        refusal(
            rig.as_actor("liaison", 3)
                .readback(&opened.responsibility_id)
                .await
        ),
        WorkRegisterRefusal::ResponsibilityNotFound
    );

    // An owner that is no mob member: no seat, no question, no hold.
    let ops = WorkOwnerKey::principal("ops").unwrap();
    let ops_item = rig.held_item(&ops, "runbook").await;
    let holds = rig.host.holds();
    let ops_opened = committed(
        rig.unbound()
            .bound_to(WorkActor::host_principal(ops.clone()).unwrap())
            .input(rig.request(WorkRegisterInput::open(ops_item.id.clone())))
            .await,
    );
    assert_eq!(ops_opened.step, WorkRegisterStep::Open);
    assert_eq!(
        rig.host.holds(),
        holds,
        "a principal's open is held on nothing"
    );
}

/// A member the host seats later on a responsibility reads, before it takes
/// over, the id and the version it must name, from the register and on the
/// host's answer alone; nobody else reads anything of it. A take-over
/// answers one refusal to a party that does not succeed, whether or not a
/// responsibility stands for the work, and a party of another graph is no
/// party of the register at a take-over either.
async fn a_successor_reads_the_version_it_takes_over_at_and_a_stranger_learns_nothing(
    kind: StoreKind,
) {
    let seated = Seated::on(kind).await;
    let plan = seated.plan.id.clone();
    let id = seated.responsibility.clone();
    // A piece of work no responsibility stands for.
    let loose = seated
        .rig
        .held_item(&member("outsider"), "loose end")
        .await
        .id;

    // Before the host seats anybody on it: nothing to read, and the same
    // answer to a take-over whether a responsibility stands or not.
    for (name, generation) in [("liaison", 9), ("liaison", 8), ("outsider", 2)] {
        let stranger = seated.rig.as_actor(name, generation);
        for work in [&plan, &loose] {
            assert_eq!(
                refusal(stranger.succession_for_work(work).await),
                WorkRegisterRefusal::ResponsibilityNotFound,
                "{name}@{generation} reads nothing"
            );
            assert_eq!(
                seated
                    .refused(
                        name,
                        generation,
                        WorkRegisterInput::take_over(work.clone(), seated.version),
                    )
                    .await,
                WorkRegisterRefusal::NotTheSuccessor,
                "{name}@{generation} does not succeed"
            );
        }
    }

    // A party that takes part reads the two facts of its own
    // responsibility, in the seat the host seats it in.
    let own = seated
        .rig
        .as_actor("liaison", 3)
        .succession_for_work(&plan)
        .await
        .unwrap();

    // The seat still stands on entry, but changes during the host's succession
    // answer below. Neither the responsibility id nor its version is then given.
    // First establish the unchanged-seat answer for the successor.
    seated.rig.host.seat("liaison", 9);
    seated
        .rig
        .host
        .succeed(&plan, party("liaison", 3), party("liaison", 9));
    // The successor was in none of the inputs: what it must name it reads
    // from the register.
    let successor = seated.rig.as_actor("liaison", 9);
    let found = successor.succession_for_work(&plan).await.unwrap();
    assert_eq!(found.responsibility, id);
    assert_eq!(found.work, plan);
    let stored = seated
        .rig
        .register
        .responsibility(REALM, &namespace(), &id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.version, stored.version);

    let asked = seated.rig.host.asks();
    *seated.rig.host.reseat_after_succession.lock().unwrap() = Some((member("liaison"), seat(10)));
    assert_eq!(
        refusal(successor.succession_for_work(&plan).await),
        WorkRegisterRefusal::ResponsibilityNotFound,
    );
    assert_eq!(
        seated.rig.host.questions()[asked..],
        ["seat", "succession", "seat"]
    );
    seated.rig.host.seat("liaison", 9);
    // It reads no more than that before it takes over.
    assert_eq!(
        refusal(successor.readback(&id).await),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    // The host's answer is for that seat only.
    for (name, generation) in [("liaison", 8), ("outsider", 2)] {
        assert_eq!(
            refusal(
                seated
                    .rig
                    .as_actor(name, generation)
                    .succession_for_work(&plan)
                    .await
            ),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
    }
    // The successor reads the two facts the party that took part read.
    assert_eq!(own, found);
    // The earlier seat is gone: a service kept from it reads nothing, as
    // any read of a seat the host no longer seats the member in.
    assert_eq!(
        refusal(
            seated
                .rig
                .as_actor("liaison", 3)
                .succession_for_work(&plan)
                .await
        ),
        WorkRegisterRefusal::ResponsibilityNotFound
    );

    // The take-over at the version read.
    let taken = committed(
        successor
            .input(
                seated
                    .rig
                    .request(WorkRegisterInput::take_over(plan.clone(), found.version)),
            )
            .await,
    );
    assert_eq!(taken.responsibility_id, id);
    assert_eq!(taken.responsibility_version, found.version + 1);
    assert_eq!(
        successor
            .readback(&id)
            .await
            .unwrap()
            .responsibility
            .responsible,
        party("liaison", 9)
    );

    // The other side of an exchange is no party of the register, whatever
    // the host answers about it.
    let other_side = WorkActor::counterpart(
        WorkExchangeId::new("ops-to-research").unwrap(),
        1,
        WorkCounterpartPartyRef::new("research-liaison").unwrap(),
    );
    seated
        .rig
        .host
        .succeed(&plan, party("liaison", 9), other_side.party().clone());
    let steps = seated.rig.steps().await;
    let across = seated.rig.unbound().bound_to(other_side);
    let result = across
        .input(seated.rig.request(WorkRegisterInput::take_over(
            plan.clone(),
            found.version + 1,
        )))
        .await;
    assert!(
        matches!(
            result,
            Err(WorkRegisterError::Graph(WorkGraphError::InvalidInput(_)))
        ),
        "{result:?}"
    );
    assert_eq!(
        refusal(across.succession_for_work(&plan).await),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    assert_eq!(seated.rig.steps().await, steps);
}

/// A take-over and an input of the earlier seat made on the same version
/// of the responsibility: exactly one of them commits and the other is
/// refused by its version, in either order and when both run at once.
async fn a_take_over_and_a_ruling_of_the_earlier_seat_on_one_version_commit_exactly_once(
    kind: StoreKind,
) {
    /// The liaison answers for the plan and is its own decider; a proposal is
    /// open; the host seats generation 9 on the responsibility.
    async fn at_the_race(kind: StoreKind) -> (Rig, WorkRegisterInput, WorkRegisterInput, u64) {
        let rig = Rig::on(kind);
        let plan = rig.held_item(&member("liaison"), "release plan").await;
        rig.host
            .grant(party("liaison", 3), &plan.id, scope(&["release.cut"]));
        let liaison = rig.as_actor("liaison", 3);
        let opened = committed(
            liaison
                .input(rig.request(WorkRegisterInput::open(plan.id.clone())))
                .await,
        );
        let id = opened.responsibility_id.clone();
        let bound = committed(
            liaison
                .input(rig.request(WorkRegisterInput::bind_decider(
                    id.clone(),
                    opened.responsibility_version,
                    to("liaison"),
                    scope(&["release.cut"]),
                )))
                .await,
        );
        let proposed = committed(
            liaison
                .input(rig.request(WorkRegisterInput::propose(
                    id.clone(),
                    bound.responsibility_version,
                    scope(&["release.cut"]),
                    "Cut on Friday?",
                )))
                .await,
        );
        let version = proposed.responsibility_version;
        rig.host
            .succeed(&plan.id, party("liaison", 3), party("liaison", 9));
        let rule = WorkRegisterInput::rule(
            id,
            version,
            proposed.proposal_id.unwrap(),
            WorkVerdict::Approved,
            "Cut on Friday.",
        );
        let take_over = WorkRegisterInput::take_over(plan.id.clone(), version);
        (rig, rule, take_over, version)
    }
    let stale = |version| WorkRegisterRefusal::StaleRegisterVersion {
        expected: version,
        current: version + 1,
    };

    // The earlier seat's ruling first.
    let (rig, rule, take_over, version) = at_the_race(kind).await;
    let steps = rig.steps().await;
    committed(rig.as_actor("liaison", 3).input(rig.request(rule)).await);
    assert_eq!(
        refusal(
            rig.as_actor("liaison", 9)
                .input(rig.request(take_over))
                .await
        ),
        stale(version)
    );
    assert_eq!(rig.steps().await, steps + 1);

    // The take-over first.
    let (rig, rule, take_over, version) = at_the_race(kind).await;
    let steps = rig.steps().await;
    committed(
        rig.as_actor("liaison", 9)
            .input(rig.request(take_over))
            .await,
    );
    assert_eq!(
        refusal(rig.as_actor("liaison", 3).input(rig.request(rule)).await),
        stale(version)
    );
    assert_eq!(rig.steps().await, steps + 1);

    // Both at once, many times: one commit, one refusal by the version.
    // On the SQLite store each round opens its own file and the two
    // inputs wait for each other's transaction, so it runs fewer rounds.
    let rounds = match kind {
        StoreKind::Memory => 64,
        StoreKind::Sqlite => 16,
    };
    for round in 0..rounds {
        let (rig, rule, take_over, version) = at_the_race(kind).await;
        let steps = rig.steps().await;
        let earlier = rig.as_actor("liaison", 3);
        let later = rig.as_actor("liaison", 9);
        let ruling = rig.request(rule);
        let taking = rig.request(take_over);
        let ruled = tokio::spawn(async move { earlier.input(ruling).await });
        let taken = tokio::spawn(async move { later.input(taking).await });
        let outcomes = [ruled.await.unwrap(), taken.await.unwrap()];
        let commits = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, Ok(WorkRegisterOutcome::Committed { .. })))
            .count();
        let stales = outcomes
            .iter()
            .filter(|outcome| {
                matches!(
                    outcome,
                    Err(WorkRegisterError::Refused(refused)) if *refused == stale(version)
                )
            })
            .count();
        assert_eq!((commits, stales), (1, 1), "round {round}: {outcomes:?}");
        assert_eq!(rig.steps().await, steps + 1, "round {round}");
    }
}

/// What a successor reads comes from the register alone: reading asks the
/// host one thing, the reader's own seat, and nothing about a grant or a
/// succession, and the same readback is read over a WorkGraph that holds
/// no item at all. The consulted and the informed participant read the
/// same rulings: they are told.
async fn a_readback_is_read_from_the_register_alone_and_the_participants_are_told(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let plan = seated.plan.id.clone();
    let proposal = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
        })
        .await
        .proposal_id
        .unwrap();
    let ruling = seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(
                id,
                version,
                proposal,
                WorkVerdict::Approved,
                "Cut on Friday.",
            )
            .with_exception(WorkRulingException::general("Not on a holiday."))
        })
        .await
        .ruling_id
        .unwrap();
    seated.rig.host.seat("liaison", 9);
    seated
        .rig
        .host
        .succeed(&plan, party("liaison", 3), party("liaison", 9));
    let work = plan.clone();
    seated
        .by("liaison", 9, |_, version| {
            WorkRegisterInput::take_over(work, version)
        })
        .await;

    // Reading asks the host for the reader's own seat and for nothing else.
    let asks = seated.rig.host.asks();
    let found = seated
        .rig
        .as_actor("liaison", 9)
        .readback(&id)
        .await
        .unwrap();
    assert_eq!(
        seated.rig.host.questions()[asks..],
        ["seat"; 2],
        "a readback checks only the reader's seat, before and after assembly"
    );
    assert_eq!(found.operative.len(), 1);
    assert_eq!(found.operative[0].ruling.id, ruling);

    // The same register over a WorkGraph that holds nothing, with the same
    // host's answers: the same readback, value for value. No item is read.
    let empty: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    let register: Arc<dyn WorkRegisterStore> = seated.rig.register.clone();
    let host: Arc<dyn WorkRegisterHostFacts> = seated.rig.host.clone();
    let bare = WorkRegisterService::new(
        WorkGraphService::with_scope(empty, REALM, namespace()),
        register,
    )
    .with_host_facts(host)
    .bound_to(actor("liaison", 9));
    assert_eq!(bare.readback(&id).await.unwrap(), found);
    assert_eq!(bare.readback_for_work(&plan).await.unwrap(), found);
    assert_eq!(seated.rig.host.questions()[asks..], ["seat"; 6]);

    // The consulted and the informed participant are told: each reads the
    // ruling with its exception, in its own role, and neither is asked
    // about.
    for (name, generation, role) in [
        ("reviewer", 1, WorkRegisterRole::Consulted),
        ("analyst", 7, WorkRegisterRole::Informed),
        ("chair", 5, WorkRegisterRole::Decider),
    ] {
        let told = seated
            .rig
            .as_actor(name, generation)
            .readback(&id)
            .await
            .unwrap();
        assert_eq!(told.reader_role, role);
        assert_eq!(told.operative, found.operative, "{name} is told the same");
        assert_eq!(
            told.operative_exceptions()
                .map(|(_, exception)| exception.clone())
                .collect::<Vec<_>>(),
            vec![WorkRulingException::general("Not on a holiday.")]
        );
    }
    // Each of the six successful reads brackets its records by the reader's seat.
    assert_eq!(seated.rig.host.questions()[asks..], ["seat"; 12]);
}

/// Every input that stands on a host answer is committed inside the hold
/// of exactly that answer, and an answer that changes between the question
/// and the commit writes nothing: the seat of a delegate, of a named
/// participant and of a decider, the decider's grant, and a succession.
async fn an_answer_that_changed_before_the_hold_writes_nothing(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let migration = rig.held_item(&member("worker"), "migration").await;
    rig.part_of(&migration, &plan).await;
    rig.host.grant(
        party("chair", 5),
        &plan.id,
        scope(&["release.cut", "release.scope"]),
    );
    let liaison = rig.as_actor("liaison", 3);
    let opened = committed(
        liaison
            .input(rig.request(WorkRegisterInput::open(plan.id.clone())))
            .await,
    );
    let mut seated = Seated {
        rig,
        plan,
        migration,
        responsibility: opened.responsibility_id.clone(),
        version: opened.responsibility_version,
    };
    let id = seated.responsibility.clone();
    let seat_of = |name: &str, generation: u64| WorkRegisterHostAnswer::Seat {
        key: member(name),
        seat: seat(generation),
    };
    let both = || scope(&["release.cut", "release.scope"]);

    // A delegation: the delegate's seat.
    let migration_id = seated.migration.id.clone();
    let delegate = |version| {
        WorkRegisterInput::delegate(id.clone(), version, migration_id.clone(), to("worker"))
    };
    seated.rig.host.before_hold(|host| host.seat("worker", 40));
    assert_eq!(
        seated.refused("liaison", 3, delegate(seated.version)).await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(seated.rig.host.last_held(), vec![seat_of("worker", 4)]);
    seated.rig.host.seat("worker", 4);
    let version = seated.version;
    seated.by("liaison", 3, |_, _| delegate(version)).await;
    assert_eq!(seated.rig.host.last_held(), vec![seat_of("worker", 4)]);

    // A named participant: its seat.
    let name = |version| {
        WorkRegisterInput::name(
            id.clone(),
            version,
            to("reviewer"),
            WorkParticipantRole::Consulted,
        )
    };
    seated.rig.host.before_hold(|host| host.unseat("reviewer"));
    assert_eq!(
        seated.refused("liaison", 3, name(seated.version)).await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    seated.rig.host.seat("reviewer", 1);
    let version = seated.version;
    seated.by("liaison", 3, |_, _| name(version)).await;
    assert_eq!(seated.rig.host.last_held(), vec![seat_of("reviewer", 1)]);

    // A decider: its seat and its grant, in one hold.
    let bind = |version| WorkRegisterInput::bind_decider(id.clone(), version, to("chair"), both());
    let plan_id = seated.plan.id.clone();
    let chair_held = vec![
        seat_of("chair", 5),
        WorkRegisterHostAnswer::Grant {
            party: party("chair", 5),
            work: plan_id.clone(),
            scope: both(),
            grant: chair_grant(),
        },
    ];
    seated.rig.host.before_hold(Host::revoke_grants);
    assert_eq!(
        seated.refused("liaison", 3, bind(seated.version)).await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    assert_eq!(seated.rig.host.last_held(), chair_held);
    seated.rig.host.grant(party("chair", 5), &plan_id, both());
    seated.rig.host.before_hold(|host| host.seat("chair", 50));
    assert_eq!(
        seated.refused("liaison", 3, bind(seated.version)).await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    seated.rig.host.seat("chair", 5);
    let version = seated.version;
    seated.by("liaison", 3, |_, _| bind(version)).await;
    assert_eq!(seated.rig.host.last_held(), chair_held);

    // A take-over: the succession.
    let plan = seated.plan.id.clone();
    seated.rig.host.seat("liaison", 9);
    seated
        .rig
        .host
        .succeed(&plan, party("liaison", 3), party("liaison", 9));
    seated.rig.host.before_hold(Host::withdraw_successions);
    assert_eq!(
        seated
            .refused(
                "liaison",
                9,
                WorkRegisterInput::take_over(plan.clone(), seated.version)
            )
            .await,
        WorkRegisterRefusal::AuthorityNotLive
    );
    let succession_held = vec![WorkRegisterHostAnswer::Succession {
        work: plan.clone(),
        earlier: party("liaison", 3),
        later: party("liaison", 9),
        generation: SUCCESSION_GENERATION,
    }];
    assert_eq!(seated.rig.host.last_held(), succession_held);
    assert_eq!(seated.stored().await.responsible, party("liaison", 3));
    seated
        .rig
        .host
        .succeed(&plan, party("liaison", 3), party("liaison", 9));
    let work = plan.clone();
    seated
        .by("liaison", 9, |_, version| {
            WorkRegisterInput::take_over(work, version)
        })
        .await;
    assert_eq!(seated.rig.host.last_held(), succession_held);
    assert_eq!(seated.stored().await.responsible, party("liaison", 9));
}

/// Every refusal code of the register is answered by some input, each with
/// nothing written: the codes met here are the whole published list.
async fn every_refusal_code_is_answered_by_some_input(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let plan = seated.plan.id.clone();
    let migration = seated.migration.id.clone();
    let cut = || scope(&["release.cut"]);
    let mut met = BTreeSet::new();
    let mut meet = |refused: WorkRegisterRefusal, code: &'static str| {
        assert_eq!(refused.code(), code);
        met.insert(code);
    };

    // actor_required
    meet(
        refusal(
            seated
                .rig
                .unbound()
                .input(seated.rig.request(WorkRegisterInput::open(plan.clone())))
                .await,
        ),
        "actor_required",
    );
    // responsibility_exists: a second open for the same work.
    meet(
        seated
            .refused("liaison", 3, WorkRegisterInput::open(plan.clone()))
            .await,
        "responsibility_exists",
    );
    // work_not_held: an open for work another party holds.
    meet(
        seated
            .refused("reviewer", 1, WorkRegisterInput::open(plan.clone()))
            .await,
        "work_not_held",
    );
    // not_responsible: a participant's attempt at each of the responsible
    // party's inputs.
    let stray = seated.rig.held_item(&member("outsider"), "stray").await.id;
    for input in [
        WorkRegisterInput::name(
            id.clone(),
            seated.version,
            to("outsider"),
            WorkParticipantRole::Informed,
        ),
        WorkRegisterInput::bind_decider(id.clone(), seated.version, to("reviewer"), cut()),
        WorkRegisterInput::delegate(id.clone(), seated.version, stray.clone(), to("outsider")),
    ] {
        for (name, generation) in [("reviewer", 1), ("analyst", 7), ("chair", 5)] {
            meet(
                seated.refused(name, generation, input.clone()).await,
                "not_responsible",
            );
        }
    }
    // responsibility_not_found: a party that takes no part.
    meet(
        seated
            .refused(
                "outsider",
                2,
                WorkRegisterInput::name(
                    id.clone(),
                    seated.version,
                    to("outsider"),
                    WorkParticipantRole::Informed,
                ),
            )
            .await,
        "responsibility_not_found",
    );
    // not_a_child: work that is no part of the responsibility's work.
    meet(
        seated
            .refused(
                "liaison",
                3,
                WorkRegisterInput::delegate(
                    id.clone(),
                    seated.version,
                    stray.clone(),
                    to("outsider"),
                ),
            )
            .await,
        "not_a_child",
    );
    // work_not_held again: a part of the work its delegate does not hold.
    let part = seated.rig.held_item(&member("outsider"), "a part").await;
    seated.rig.part_of(&part, &seated.plan).await;
    meet(
        seated
            .refused(
                "liaison",
                3,
                WorkRegisterInput::delegate(
                    id.clone(),
                    seated.version,
                    part.id.clone(),
                    to("reviewer"),
                ),
            )
            .await,
        "work_not_held",
    );
    // responsibility_exists again: a child that has a responsibility.
    meet(
        seated
            .refused(
                "liaison",
                3,
                WorkRegisterInput::delegate(
                    id.clone(),
                    seated.version,
                    migration.clone(),
                    to("worker"),
                ),
            )
            .await,
        "responsibility_exists",
    );
    // participant_not_seated: a member the host seats nowhere.
    meet(
        seated
            .refused(
                "liaison",
                3,
                WorkRegisterInput::name(
                    id.clone(),
                    seated.version,
                    to("nobody"),
                    WorkParticipantRole::Informed,
                ),
            )
            .await,
        "participant_not_seated",
    );
    // participant_exists
    meet(
        seated
            .refused(
                "liaison",
                3,
                WorkRegisterInput::name(
                    id.clone(),
                    seated.version,
                    to("reviewer"),
                    WorkParticipantRole::Consulted,
                ),
            )
            .await,
        "participant_exists",
    );
    // work_not_under_responsibility: a proposal about work elsewhere.
    meet(
        seated
            .refused(
                "liaison",
                3,
                WorkRegisterInput::propose(id.clone(), seated.version, cut(), "And the stray?")
                    .affecting(vec![stray.clone()]),
            )
            .await,
        "work_not_under_responsibility",
    );
    let proposal = seated
        .liaison(|id, version| WorkRegisterInput::propose(id, version, cut(), "Cut on Friday?"))
        .await
        .proposal_id
        .unwrap();
    // proposal_not_found: an id that names none.
    meet(
        seated
            .refused(
                "reviewer",
                1,
                WorkRegisterInput::answer(
                    id.clone(),
                    seated.version,
                    WorkProposalId::generated(),
                    "Which one?",
                ),
            )
            .await,
        "proposal_not_found",
    );
    // not_the_decider
    let rule = |version, statement: &str| {
        WorkRegisterInput::rule(
            id.clone(),
            version,
            proposal.clone(),
            WorkVerdict::Approved,
            statement,
        )
    };
    meet(
        seated
            .refused("reviewer", 1, rule(seated.version, "Cut."))
            .await,
        "not_the_decider",
    );
    // work_not_under_responsibility again: an exception about work the
    // proposal does not affect.
    meet(
        seated
            .refused(
                "chair",
                5,
                rule(seated.version, "Cut.").with_exception(WorkRulingException::about(
                    migration.clone(),
                    "Not the migration.",
                )),
            )
            .await,
        "work_not_under_responsibility",
    );
    // ruling_not_operative: a replacement of a ruling that does not exist.
    meet(
        seated
            .refused(
                "chair",
                5,
                rule(seated.version, "Cut.").superseding(WorkRulingId::generated()),
            )
            .await,
        "ruling_not_operative",
    );
    // authority_not_known: a host that cannot read its grants now.
    seated.rig.host.set_unreadable(true);
    meet(
        seated
            .refused("chair", 5, rule(seated.version, "Cut."))
            .await,
        "authority_not_known",
    );
    seated.rig.host.set_unreadable(false);
    // authority_not_live: a grant the host no longer gives.
    seated.rig.host.revoke_grants();
    meet(
        seated
            .refused("chair", 5, rule(seated.version, "Cut."))
            .await,
        "authority_not_live",
    );
    seated.rig.host.grant(
        party("chair", 5),
        &plan,
        scope(&["release.cut", "release.scope"]),
    );
    // stale_register_version
    meet(
        seated
            .refused("chair", 5, rule(seated.version - 1, "Cut."))
            .await,
        "stale_register_version",
    );
    let version = seated.version;
    let ruled = seated
        .by("chair", 5, |_, _| rule(version, "Cut."))
        .await
        .ruling_id
        .unwrap();
    // proposal_not_open: an answer to a proposal that was ruled on.
    meet(
        seated
            .refused(
                "reviewer",
                1,
                WorkRegisterInput::answer(id.clone(), seated.version, proposal.clone(), "Late."),
            )
            .await,
        "proposal_not_open",
    );
    // outside_decider_scope
    let budget = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["budget"]), "Double it?")
        })
        .await
        .proposal_id
        .unwrap();
    meet(
        seated
            .refused(
                "chair",
                5,
                WorkRegisterInput::rule(
                    id.clone(),
                    seated.version,
                    budget,
                    WorkVerdict::Approved,
                    "Doubled.",
                ),
            )
            .await,
        "outside_decider_scope",
    );
    // replacement_too_narrow: the first ruling was about one topic; a
    // proposal about another does not cover it.
    let other_topic = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.scope"]), "And the scope?")
        })
        .await
        .proposal_id
        .unwrap();
    meet(
        seated
            .refused(
                "chair",
                5,
                WorkRegisterInput::rule(
                    id.clone(),
                    seated.version,
                    other_topic,
                    WorkVerdict::Approved,
                    "As scoped.",
                )
                .superseding(ruled),
            )
            .await,
        "replacement_too_narrow",
    );
    // not_the_successor
    meet(
        seated
            .refused(
                "outsider",
                2,
                WorkRegisterInput::take_over(plan.clone(), seated.version),
            )
            .await,
        "not_the_successor",
    );

    assert_eq!(
        met.into_iter().collect::<Vec<_>>(),
        {
            let mut all = WORK_REGISTER_REFUSAL_CODES.to_vec();
            all.sort_unstable();
            all
        },
        "every published refusal code is met by a row"
    );
}

/// A key is its caller's, seat included: the same key text used by another
/// party, and by a later seat of the same member name, is another key and
/// commits its own input.
async fn the_same_key_text_of_another_caller_or_a_later_seat_is_another_key(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let plan = seated.plan.id.clone();
    let shared = WorkAdmissionKey::new("the-same-text").unwrap();
    let proposed = committed(
        seated
            .rig
            .as_actor("liaison", 3)
            .input(WorkRegisterRequest::new(
                shared.clone(),
                WorkRegisterInput::propose(
                    id.clone(),
                    seated.version,
                    scope(&["release.cut"]),
                    "Cut on Friday?",
                ),
            ))
            .await,
    );
    seated.version = proposed.responsibility_version;
    let proposal = proposed.proposal_id.clone().unwrap();
    // Another party, the same key text, another input: its own commit.
    let answered = committed(
        seated
            .rig
            .as_actor("reviewer", 1)
            .input(WorkRegisterRequest::new(
                shared.clone(),
                WorkRegisterInput::answer(id.clone(), seated.version, proposal, "Ready."),
            ))
            .await,
    );
    assert_eq!(answered.step, WorkRegisterStep::Answer);
    seated.version = answered.responsibility_version;
    // A later seat of the liaison's name, the same key text: not the earlier
    // seat's replay, and not its conflict.
    seated.rig.host.seat("liaison", 9);
    seated
        .rig
        .host
        .succeed(&plan, party("liaison", 3), party("liaison", 9));
    let taken = committed(
        seated
            .rig
            .as_actor("liaison", 9)
            .input(WorkRegisterRequest::new(
                shared.clone(),
                WorkRegisterInput::take_over(plan.clone(), seated.version),
            ))
            .await,
    );
    assert_eq!(taken.step, WorkRegisterStep::TakeOver);
    // Each caller's key holds its own receipt.
    for (name, generation, receipt) in [
        ("liaison", 3, &proposed),
        ("reviewer", 1, &answered),
        ("liaison", 9, &taken),
    ] {
        assert_eq!(
            seated
                .rig
                .register
                .register_input(REALM, &namespace(), &party(name, generation), &shared)
                .await
                .unwrap()
                .as_ref(),
            Some(receipt),
            "{name}@{generation}"
        );
    }
}

/// Changes made after the proposals have been read. The writer uses the
/// underlying store, not this wrapper.
enum RegisterReadChange {
    ProposalsUnavailable,
    ReseatOnFinalLookup(Arc<Host>),
    Submit(Box<(WorkRegisterService, WorkRegisterRequest)>),
}

enum RegisterCommitChange {
    Release(WorkItemId),
    SetAudience(WorkItemId, crate::WorkAudience),
    /// A competing writer finishes after the caller looked up the key and
    /// prepared its step, but before the real store receives that step.
    CompetingInput(Box<(WorkRegisterService, WorkRegisterRequest)>),
    /// Other keys advance the version before the original held commit.
    AdvanceVersion(Vec<(WorkRegisterService, WorkRegisterRequest)>),
}

/// The graph change precedes the held commit. The read change follows the
/// component read. Neither depends on a timer or thread race.
struct InterleavedRegisterStore {
    inner: Arc<dyn WorkRegisterStore>,
    graph: WorkGraphService,
    before_commit: Mutex<Option<RegisterCommitChange>>,
    during_read: Mutex<Option<RegisterReadChange>>,
    reseat_on_lookup: Mutex<Option<(WorkResponsibilityId, Arc<Host>)>>,
}

impl InterleavedRegisterStore {
    async fn set_audience(
        &self,
        id: WorkItemId,
        audience: crate::WorkAudience,
    ) -> Result<(), WorkGraphError> {
        let host = self.graph.clone().with_audience_grant(
            crate::WorkGraphAudienceGrant::host().assigning([audience.clone()]),
        );
        let item = host.get(None, None, id.clone()).await?;
        host.set_audience(None, None, id, item.revision, Some(audience))
            .await?;
        Ok(())
    }
}

#[async_trait]
impl WorkRegisterStore for InterleavedRegisterStore {
    async fn register_time_utc(&self) -> Result<chrono::DateTime<chrono::Utc>, WorkGraphError> {
        self.inner.register_time_utc().await
    }

    async fn commit_step(
        &self,
        step: WorkRegisterStepCommit,
        hold: Option<&dyn crate::register_store::WorkRegisterCommitHold>,
    ) -> Result<WorkRegisterHeldStepOutcome, WorkGraphError> {
        let change = self.before_commit.lock().unwrap().take();
        match change {
            Some(RegisterCommitChange::Release(id)) => {
                let item = self.graph.get(None, None, id.clone()).await?;
                self.graph
                    .release(ReleaseWorkItemRequest {
                        id,
                        realm_id: None,
                        namespace: None,
                        expected_revision: item.revision,
                    })
                    .await?;
            }
            Some(RegisterCommitChange::SetAudience(id, audience)) => {
                self.set_audience(id, audience).await?;
            }
            Some(RegisterCommitChange::CompetingInput(write)) => {
                let (writer, request) = *write;
                committed(writer.input(request).await);
                let outcome = self.inner.commit_step(step, hold).await?;
                assert!(matches!(
                    &outcome,
                    WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::KeyRecorded(_))
                ));
                return Ok(outcome);
            }
            Some(RegisterCommitChange::AdvanceVersion(writes)) => {
                for (writer, request) in writes {
                    committed(writer.input(request).await);
                }
                let outcome = self.inner.commit_step(step, hold).await?;
                assert!(matches!(
                    &outcome,
                    WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::VersionMoved(Some(
                        _
                    )))
                ));
                return Ok(outcome);
            }
            None => {}
        }
        self.inner.commit_step(step, hold).await
    }

    async fn responsibility(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkResponsibilityId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError> {
        let row = self.inner.responsibility(realm_id, namespace, id).await?;
        let pending = self
            .reseat_on_lookup
            .lock()
            .unwrap()
            .take_if(|(owner, _)| &*owner == id);
        if let Some((_, host)) = pending {
            host.seat("liaison", 9);
        }
        Ok(row)
    }

    async fn responsibility_for_work(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        work: &WorkItemId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError> {
        self.inner
            .responsibility_for_work(realm_id, namespace, work)
            .await
    }

    async fn delegated_under(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent: &WorkResponsibilityId,
    ) -> Result<Vec<WorkResponsibility>, WorkGraphError> {
        self.inner
            .delegated_under(realm_id, namespace, parent)
            .await
    }

    async fn proposal(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkProposalId,
    ) -> Result<Option<WorkProposal>, WorkGraphError> {
        self.inner.proposal(realm_id, namespace, id).await
    }

    async fn proposals_of(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
    ) -> Result<Vec<WorkProposal>, WorkGraphError> {
        let proposals = self
            .inner
            .proposals_of(realm_id, namespace, responsibility)
            .await?;
        let change = self.during_read.lock().unwrap().take();
        match change {
            Some(RegisterReadChange::ProposalsUnavailable) => {
                return Err(WorkGraphError::Store(
                    "register proposals unavailable".to_string(),
                ));
            }
            Some(RegisterReadChange::ReseatOnFinalLookup(host)) => {
                *self.reseat_on_lookup.lock().unwrap() = Some((responsibility.clone(), host));
            }
            Some(RegisterReadChange::Submit(write)) => {
                let (writer, request) = *write;
                committed(writer.input(request).await);
            }
            None => {}
        }
        Ok(proposals)
    }

    async fn ruling(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkRulingId,
    ) -> Result<Option<WorkRuling>, WorkGraphError> {
        self.inner.ruling(realm_id, namespace, id).await
    }

    async fn rulings_of(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
    ) -> Result<Vec<WorkRuling>, WorkGraphError> {
        self.inner
            .rulings_of(realm_id, namespace, responsibility)
            .await
    }

    async fn register_input(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkRegisterReceipt>, WorkGraphError> {
        self.inner
            .register_input(realm_id, namespace, caller, key)
            .await
    }

    async fn proposal_commitment(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        proposer: &WorkOrderParty,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Result<Option<crate::WorkProposalCommitment>, WorkGraphError> {
        let commitment = self
            .inner
            .proposal_commitment(realm_id, namespace, proposer, responsibility, proposal)
            .await?;
        // A citation does not commit. Apply the graph change at its last
        // component read instead, before the service returns the citation.
        let change = self
            .before_commit
            .lock()
            .unwrap()
            .take_if(|change| matches!(change, RegisterCommitChange::SetAudience(..)));
        if let Some(RegisterCommitChange::SetAudience(id, audience)) = change {
            self.set_audience(id, audience).await?;
        }
        Ok(commitment)
    }

    async fn register_events(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkRegisterEvent>, WorkGraphError> {
        self.inner.register_events(realm_id, namespace).await
    }
}

/// The work an input stands on being held is read inside its commit: an
/// item its holder released after the service looked and before the step
/// was committed is answered `work_not_held`, for an open and for a
/// delegation, and nothing is written.
async fn work_released_before_the_commit_admits_nothing(kind: StoreKind) {
    // An open: the opener released the item.
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let steps = rig.steps().await;
    let request = rig.request(WorkRegisterInput::open(plan.id.clone()));
    let key = request.key.clone();
    assert_eq!(
        refusal(
            rig.released_before_commit(&plan.id)
                .bound_to(actor("liaison", 3))
                .input(request)
                .await
        ),
        WorkRegisterRefusal::WorkNotHeld
    );
    assert_eq!(rig.steps().await, steps);
    assert_eq!(
        rig.register
            .responsibility_for_work(REALM, &namespace(), &plan.id)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        rig.register
            .register_input(REALM, &namespace(), &party("liaison", 3), &key)
            .await
            .unwrap(),
        None
    );

    // A delegation: the delegate released the child item.
    let seated = Seated::on(kind).await;
    seated.rig.host.seat("helper", 6);
    let part = seated.rig.held_item(&member("helper"), "a part").await;
    seated.rig.part_of(&part, &seated.plan).await;
    let steps = seated.rig.steps().await;
    let stored = seated.stored().await;
    assert_eq!(
        refusal(
            seated
                .rig
                .released_before_commit(&part.id)
                .bound_to(actor("liaison", 3))
                .input(seated.rig.request(WorkRegisterInput::delegate(
                    seated.responsibility.clone(),
                    seated.version,
                    part.id.clone(),
                    to("helper"),
                )))
                .await
        ),
        WorkRegisterRefusal::WorkNotHeld
    );
    assert_eq!(seated.rig.steps().await, steps);
    assert_eq!(seated.stored().await, stored);
    assert_eq!(
        seated
            .rig
            .register
            .responsibility_for_work(REALM, &namespace(), &part.id)
            .await
            .unwrap(),
        None
    );
}

/// Everything a row reads of the register, from the store and through
/// the service.
#[derive(Debug, PartialEq)]
struct RegisterReads {
    responsibility: Option<WorkResponsibility>,
    for_plan: Option<WorkResponsibility>,
    for_migration: Option<WorkResponsibility>,
    delegated: Vec<WorkResponsibility>,
    proposals: Vec<WorkProposal>,
    rulings: Vec<WorkRuling>,
    ledger: Vec<WorkRegisterEvent>,
    readbacks: Vec<crate::register::WorkRegisterReadback>,
    succession: crate::register::WorkSuccessionRead,
}

impl RegisterReads {
    async fn of(seated: &Seated) -> Self {
        let register = &seated.rig.register;
        let id = &seated.responsibility;
        let (plan, migration) = (&seated.plan.id, &seated.migration.id);
        let mut readbacks = Vec::new();
        for (name, generation) in [
            ("liaison", 9),
            ("chair", 5),
            ("reviewer", 1),
            ("analyst", 7),
        ] {
            readbacks.push(
                seated
                    .rig
                    .as_actor(name, generation)
                    .readback(id)
                    .await
                    .unwrap(),
            );
        }
        readbacks.push(
            seated
                .rig
                .as_actor("worker", 4)
                .readback_for_work(migration)
                .await
                .unwrap(),
        );
        Self {
            responsibility: register
                .responsibility(REALM, &namespace(), id)
                .await
                .unwrap(),
            for_plan: register
                .responsibility_for_work(REALM, &namespace(), plan)
                .await
                .unwrap(),
            for_migration: register
                .responsibility_for_work(REALM, &namespace(), migration)
                .await
                .unwrap(),
            delegated: register
                .delegated_under(REALM, &namespace(), id)
                .await
                .unwrap(),
            proposals: register
                .proposals_of(REALM, &namespace(), id)
                .await
                .unwrap(),
            rulings: register.rulings_of(REALM, &namespace(), id).await.unwrap(),
            ledger: register.register_events(REALM, &namespace()).await.unwrap(),
            readbacks,
            succession: seated
                .rig
                .as_actor("liaison", 9)
                .succession_for_work(plan)
                .await
                .unwrap(),
        }
    }
}

/// The four facts a successor's read stands on, read from the register:
/// the replaced ruling is superseded by the one that replaced it; that one
/// is the operative ruling, with its exceptions; the decider's grant and
/// its source are the ones the host answered (at the binding, and at each
/// ruling); and a seat that shares only the member's name is no successor.
async fn the_four_reads(seated: &Seated, replaced: &WorkRulingId, operative: &WorkRulingId) {
    let plan = seated.plan.id.clone();
    let migration = seated.migration.id.clone();
    let first = seated
        .rig
        .register
        .ruling(REALM, &namespace(), replaced)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (first.state, first.superseded_by.as_ref()),
        (WorkRulingState::Superseded, Some(operative))
    );

    let found = seated
        .rig
        .as_actor("liaison", 9)
        .readback_for_work(&plan)
        .await
        .unwrap();
    assert_eq!(found.reader_role, WorkRegisterRole::Responsible);
    assert_eq!(
        found
            .operative
            .iter()
            .map(|read| (read.ruling.id.clone(), read.ruling.state))
            .collect::<Vec<_>>(),
        vec![(operative.clone(), WorkRulingState::Operative)]
    );
    assert_eq!(
        found
            .operative_exceptions()
            .map(|(ruling, exception)| (ruling.clone(), exception.clone()))
            .collect::<Vec<_>>(),
        vec![
            (
                operative.clone(),
                WorkRulingException::general("Hotfixes still ship.")
            ),
            (
                operative.clone(),
                WorkRulingException::about(migration, "The migration is frozen.")
            ),
        ]
    );
    assert_eq!(
        found
            .superseded
            .iter()
            .map(|read| read.ruling.clone())
            .collect::<Vec<_>>(),
        vec![first.clone()]
    );

    let binding = found.responsibility.decider.clone().unwrap();
    assert_eq!(binding.party, party("chair", 5));
    assert_eq!(binding.grant, chair_grant());
    assert_eq!(
        binding.grant.source,
        WorkGrantSource::host_declaration("mob-definition/alpha").unwrap()
    );
    for ruling in [&first, &found.operative[0].ruling] {
        assert_eq!(ruling.decider.party, party("chair", 5));
        assert_eq!(ruling.grant, renewed_grant());
        assert_eq!(
            ruling.grant.source,
            WorkGrantSource::principal(WorkOwnerKey::principal("release-office").unwrap())
        );
    }

    for generation in [3, 8] {
        let same_name = seated.rig.as_actor("liaison", generation);
        assert_eq!(
            refusal(same_name.readback(&seated.responsibility).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
        assert_eq!(
            refusal(same_name.succession_for_work(&plan).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
        assert_eq!(
            seated
                .refused(
                    "liaison",
                    generation,
                    WorkRegisterInput::take_over(plan.clone(), seated.version),
                )
                .await,
            WorkRegisterRefusal::NotTheSuccessor
        );
    }
}

/// The register is read from its store alone. After the store is opened
/// again every read is what it was before, the four facts a successor's
/// read stands on hold as they did, a key recorded before is answered with
/// its first receipt, and the register goes on from the version it stood
/// at.
async fn the_register_reads_the_same_after_its_store_is_opened_again(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let plan = seated.plan.id.clone();
    let migration = seated.migration.id.clone();
    let both = vec![plan.clone(), migration.clone()];
    // The host renews the chair's grant before anything is ruled.
    seated.rig.host.revoke_grants();
    seated.rig.host.grant_as(
        party("chair", 5),
        &plan,
        scope(&["release.cut", "release.scope"]),
        renewed_grant(),
    );

    // A proposal with an answer, the ruling on it with an exception, and
    // a second ruling that replaces it, with two.
    let affects = both.clone();
    let first = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
                .affecting(affects)
        })
        .await
        .proposal_id
        .unwrap();
    let proposal = first.clone();
    seated
        .by("reviewer", 1, |id, version| {
            WorkRegisterInput::answer(id, version, proposal, "The migration is not ready.")
        })
        .await;
    let about = migration.clone();
    let replaced = seated
        .by("chair", 5, |id, version| {
            WorkRegisterInput::rule(id, version, first, WorkVerdict::Approved, "Cut on Friday.")
                .with_exception(WorkRulingException::about(
                    about,
                    "The migration ships a week later.",
                ))
        })
        .await
        .ruling_id
        .unwrap();
    let affects = both.clone();
    let second = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Still Friday?")
                .affecting(affects)
        })
        .await
        .proposal_id
        .unwrap();
    let ruling_again = seated.rig.request(
        WorkRegisterInput::rule(
            id.clone(),
            seated.version,
            second,
            WorkVerdict::Rejected,
            "No cut this week.",
        )
        .with_exception(WorkRulingException::general("Hotfixes still ship."))
        .with_exception(WorkRulingException::about(
            migration.clone(),
            "The migration is frozen.",
        ))
        .superseding(replaced.clone()),
    );
    let ruled = committed(
        seated
            .rig
            .as_actor("chair", 5)
            .input(ruling_again.clone())
            .await,
    );
    seated.version = ruled.responsibility_version;
    let operative = ruled.ruling_id.clone().unwrap();

    // The host seats generation 9 on the responsibility, and only it.
    seated.rig.host.seat("liaison", 9);
    seated
        .rig
        .host
        .succeed(&plan, party("liaison", 3), party("liaison", 9));
    let work = plan.clone();
    seated
        .by("liaison", 9, |_, version| {
            WorkRegisterInput::take_over(work, version)
        })
        .await;

    the_four_reads(&seated, &replaced, &operative).await;
    let before = RegisterReads::of(&seated).await;
    assert_eq!(before.rulings.len(), 2);
    assert_eq!(before.proposals.len(), 2);
    assert_eq!(before.delegated.len(), 1);

    seated.rig.reopen();

    assert_eq!(RegisterReads::of(&seated).await, before);
    the_four_reads(&seated, &replaced, &operative).await;

    // A key recorded before is answered with its first receipt.
    let steps = seated.rig.steps().await;
    assert_eq!(
        seated
            .rig
            .as_actor("chair", 5)
            .input(ruling_again)
            .await
            .unwrap(),
        WorkRegisterOutcome::Replayed { receipt: ruled }
    );
    assert_eq!(seated.rig.steps().await, steps);

    // The register goes on from the version it stood at.
    let next = seated
        .by("liaison", 9, |id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "And next week?")
        })
        .await;
    assert_eq!(
        Some(next.responsibility_version),
        before
            .responsibility
            .as_ref()
            .map(|responsibility| responsibility.version + 1)
    );
    the_four_reads(&seated, &replaced, &operative).await;
}

/// A ruling names the ruling it replaces by its id, and that ruling is
/// looked up under the responsibility the input is made on. A decider that
/// names a ruling of ANOTHER responsibility, one it is the decider of as
/// well, reads neither that ruling nor its proposal: the answer is
/// `ruling_not_operative`, and never the fault of a record of the other
/// responsibility.
async fn a_ruling_of_another_responsibility_is_not_read_to_be_replaced(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let migration = seated.migration.id.clone();

    // The delegated child gets its own decider, a proposal and a ruling.
    seated
        .rig
        .host
        .grant(party("chair", 5), &migration, scope(&["release.cut"]));
    let child = seated
        .rig
        .register
        .responsibility_for_work(REALM, &namespace(), &migration)
        .await
        .unwrap()
        .unwrap();
    let worker = seated.rig.as_actor("worker", 4);
    let chair = seated.rig.as_actor("chair", 5);
    let bound = committed(
        worker
            .input(seated.rig.request(WorkRegisterInput::bind_decider(
                child.id.clone(),
                child.version,
                to("chair"),
                scope(&["release.cut"]),
            )))
            .await,
    );
    let proposed = committed(
        worker
            .input(seated.rig.request(WorkRegisterInput::propose(
                child.id.clone(),
                bound.responsibility_version,
                scope(&["release.cut"]),
                "Migrate on Friday?",
            )))
            .await,
    );
    let other_proposal = proposed.proposal_id.clone().unwrap();
    let ruled = committed(
        chair
            .input(seated.rig.request(WorkRegisterInput::rule(
                child.id.clone(),
                proposed.responsibility_version,
                other_proposal.clone(),
                WorkVerdict::Approved,
                "Migrate on Friday.",
            )))
            .await,
    );
    let other_ruling = ruled.ruling_id.clone().unwrap();

    // A proposal on the plan's responsibility, and the chair's ruling on
    // it that names the child's ruling as the one it replaces.
    let own = seated
        .liaison(|id, version| {
            WorkRegisterInput::propose(id, version, scope(&["release.cut"]), "Cut on Friday?")
        })
        .await
        .proposal_id
        .unwrap();
    let replacing = |version: u64| {
        WorkRegisterInput::rule(
            id.clone(),
            version,
            own.clone(),
            WorkVerdict::Approved,
            "Cut on Friday.",
        )
        .superseding(other_ruling.clone())
    };
    assert_eq!(
        seated.refused("chair", 5, replacing(seated.version)).await,
        WorkRegisterRefusal::RulingNotOperative
    );

    // Written past the service: the child's proposal says it is open and
    // still names its ruling, which is no state of the ruling lifecycle.
    let mut broken = seated
        .rig
        .register
        .proposal(REALM, &namespace(), &other_proposal)
        .await
        .unwrap()
        .unwrap();
    broken.state = WorkProposalState::Open;
    let mut child = seated
        .rig
        .register
        .responsibility(REALM, &namespace(), &child.id)
        .await
        .unwrap()
        .unwrap();
    let expected_version = child.version;
    child.version += 1;
    let at = child.updated_at;
    let receipt = WorkRegisterReceipt {
        responsibility_id: child.id.clone(),
        responsibility_version: child.version,
        step: WorkRegisterStep::Answer,
        child_id: None,
        proposal_id: Some(other_proposal.clone()),
        ruling_id: None,
        supersedes: None,
        identity: WorkAdmission {
            key: seated.rig.key(),
            request_digest: "v1:sha256:written-past-the-service".to_string(),
        },
        at,
    };
    let event = WorkRegisterEvent {
        seq: 0,
        realm_id: REALM.to_string(),
        namespace: namespace(),
        responsibility_id: child.id.clone(),
        responsibility_version: child.version,
        step: WorkRegisterStep::Answer,
        actor: actor("worker", 4).record(),
        proposal_id: Some(other_proposal.clone()),
        ruling_id: None,
        at,
    };
    let child_id = child.id.clone();
    let child_version = child.version;
    assert_eq!(
        seated
            .rig
            .register
            .commit_step(
                WorkRegisterStepCommit {
                    caller: party("worker", 4),
                    receipt,
                    responsibility: child,
                    expected_version: Some(expected_version),
                    held_work: Vec::new(),
                    item_reader: None,
                    child: None,
                    proposal: Some(broken),
                    rulings: Vec::new(),
                    event,
                },
                None,
            )
            .await
            .unwrap(),
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::Committed)
    );

    // An input made ON the child's responsibility meets the broken record
    // and is a fault of the store's content.
    let on_the_child = chair
        .input(seated.rig.request(WorkRegisterInput::answer(
            child_id,
            child_version,
            other_proposal,
            "Noted.",
        )))
        .await;
    assert!(
        matches!(
            on_the_child,
            Err(WorkRegisterError::Graph(WorkGraphError::Store(_)))
        ),
        "{on_the_child:?}"
    );
    // The ruling on the plan's responsibility does not: it reads no
    // record of the child's, and is answered as before.
    assert_eq!(
        seated.refused("chair", 5, replacing(seated.version)).await,
        WorkRegisterRefusal::RulingNotOperative
    );
}

/// Writes `responsibility` past the service at version 0: a held record at
/// version 0 is no state of the responsibility lifecycle.
async fn break_responsibility(rig: &Rig, mut responsibility: WorkResponsibility) {
    let expected_version = responsibility.version;
    responsibility.version = 0;
    let at = responsibility.updated_at;
    let id = responsibility.id.clone();
    let receipt = WorkRegisterReceipt {
        responsibility_id: id.clone(),
        responsibility_version: 0,
        step: WorkRegisterStep::Name,
        child_id: None,
        proposal_id: None,
        ruling_id: None,
        supersedes: None,
        identity: WorkAdmission {
            key: rig.key(),
            request_digest: "v1:sha256:written-past-the-service".to_string(),
        },
        at,
    };
    let event = WorkRegisterEvent {
        seq: 0,
        realm_id: REALM.to_string(),
        namespace: namespace(),
        responsibility_id: id,
        responsibility_version: 0,
        step: WorkRegisterStep::Name,
        actor: actor("liaison", 3).record(),
        proposal_id: None,
        ruling_id: None,
        at,
    };
    assert_eq!(
        rig.register
            .commit_step(
                WorkRegisterStepCommit {
                    caller: party("liaison", 3),
                    receipt,
                    responsibility,
                    expected_version: Some(expected_version),
                    held_work: Vec::new(),
                    item_reader: None,
                    child: None,
                    proposal: None,
                    rulings: Vec::new(),
                    event,
                },
                None,
            )
            .await
            .unwrap(),
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::Committed)
    );
}

fn store_fault<T: Debug>(result: &Result<T, WorkRegisterError>) -> bool {
    matches!(
        result,
        Err(WorkRegisterError::Graph(WorkGraphError::Store(_)))
    )
}

/// A responsibility an input names is read as the caller takes part in
/// it, and the caller is judged before any other record is read. A caller
/// with no part that names a responsibility whose stored record is no
/// state of the responsibility lifecycle is answered as if there were
/// none, by a naming, a binding and a delegation, and never with the fault
/// of a record it has no part in. The responsible party meets the fault.
/// A delegation by a caller that is not the responsible party reads no
/// record of the child work either.
async fn a_caller_with_no_part_reads_no_responsibility_it_names(kind: StoreKind) {
    // The plan's own record is broken.
    let seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    break_responsibility(&seated.rig, seated.stored().await).await;
    let inputs = |id: &WorkResponsibilityId, child: &WorkItemId| {
        vec![
            (
                "a naming",
                WorkRegisterInput::name(
                    id.clone(),
                    0,
                    to("outsider"),
                    WorkParticipantRole::Informed,
                ),
            ),
            (
                "a binding",
                WorkRegisterInput::bind_decider(
                    id.clone(),
                    0,
                    to("chair"),
                    scope(&["release.cut"]),
                ),
            ),
            (
                "a delegation",
                WorkRegisterInput::delegate(id.clone(), 0, child.clone(), to("worker")),
            ),
        ]
    };
    let steps = seated.rig.steps().await;
    for (what, input) in inputs(&id, &seated.migration.id) {
        let met = seated
            .rig
            .as_actor("liaison", 3)
            .input(seated.rig.request(input.clone()))
            .await;
        assert!(
            store_fault(&met),
            "{what} by the responsible party: {met:?}"
        );
        assert_eq!(
            seated.refused("outsider", 2, input).await,
            WorkRegisterRefusal::ResponsibilityNotFound,
            "{what} by a party with no part"
        );
    }
    assert_eq!(seated.rig.steps().await, steps);

    // The plan stands as it was made; the record of the delegated child
    // work is broken.
    let seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let child = seated
        .rig
        .register
        .responsibility_for_work(REALM, &namespace(), &seated.migration.id)
        .await
        .unwrap()
        .unwrap();
    break_responsibility(&seated.rig, child).await;
    let again = |version: u64| {
        WorkRegisterInput::delegate(
            id.clone(),
            version,
            seated.migration.id.clone(),
            to("worker"),
        )
    };
    // A consulted participant and a party with no part are answered about
    // the plan alone.
    assert_eq!(
        seated.refused("reviewer", 1, again(seated.version)).await,
        WorkRegisterRefusal::NotResponsible
    );
    assert_eq!(
        seated.refused("outsider", 2, again(seated.version)).await,
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    // The responsible party asks whether a responsibility stands for the
    // child work, and that record answers.
    let met = seated
        .rig
        .as_actor("liaison", 3)
        .input(seated.rig.request(again(seated.version)))
        .await;
    assert!(store_fault(&met), "{met:?}");
}

/// The in-seat read forms are made only while the host seats the bound
/// member in the seat the service is bound in, and the seat is judged
/// before any record is read: a member the host moved, a member it seats
/// nowhere and a service with no host answers read exactly what a party
/// with no part reads; while the host cannot read its roster every member's
/// read answers `authority_not_known`, whatever it names; a principal has
/// no seat and the host is asked nothing.
async fn a_read_in_seat_is_made_only_for_the_seat_the_host_seats_now(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let bound = rig.as_actor("liaison", 3);
    let opened = committed(
        bound
            .input(rig.request(WorkRegisterInput::open(plan.id.clone())))
            .await,
    );
    let id = opened.responsibility_id.clone();
    let not_found = WorkRegisterRefusal::ResponsibilityNotFound;

    // In its seat the member reads what the plain forms read.
    assert_eq!(
        bound.readback_in_seat(&id).await.unwrap(),
        bound.readback(&id).await.unwrap()
    );
    assert_eq!(
        bound.readback_for_work_in_seat(&plan.id).await.unwrap(),
        bound.readback_for_work(&plan.id).await.unwrap()
    );
    // What a party with no part reads, in the seat the host seats it in.
    let stranger = rig.as_actor("outsider", 2);
    assert_eq!(refusal(stranger.readback_in_seat(&id).await), not_found);

    // The host moves the member to another seat.
    rig.host.seat("liaison", 4);
    assert_eq!(refusal(bound.readback_in_seat(&id).await), not_found);
    assert_eq!(
        refusal(bound.readback_for_work_in_seat(&plan.id).await),
        not_found
    );
    // The seat the member sits in now takes no part either: the name alone
    // makes no successor.
    assert_eq!(
        refusal(rig.as_actor("liaison", 4).readback_in_seat(&id).await),
        not_found
    );

    // The host seats the member nowhere.
    rig.host.unseat("liaison");
    assert_eq!(refusal(bound.readback_in_seat(&id).await), not_found);

    // The host seats the member in that very seat again.
    rig.host.seat("liaison", 3);
    assert!(bound.readback_in_seat(&id).await.is_ok());
    assert!(bound.readback_for_work_in_seat(&plan.id).await.is_ok());

    // The host cannot read its roster: no record is read for any member,
    // whatever the read names.
    rig.host.set_unreadable(true);
    let not_known = WorkRegisterRefusal::AuthorityNotKnown;
    assert_eq!(refusal(bound.readback_in_seat(&id).await), not_known);
    assert_eq!(
        refusal(bound.readback_for_work_in_seat(&plan.id).await),
        not_known
    );
    assert_eq!(refusal(stranger.readback_in_seat(&id).await), not_known);
    assert_eq!(
        refusal(
            stranger
                .readback_in_seat(&WorkResponsibilityId::new("resp_no_such").unwrap())
                .await
        ),
        not_known
    );
    rig.host.set_unreadable(false);
    assert!(bound.readback_in_seat(&id).await.is_ok());

    // No host answers installed: a member's seat cannot be judged, and
    // nothing is read.
    let hostless =
        WorkRegisterService::new(rig.graph(), rig.register.clone()).bound_to(actor("liaison", 3));
    assert_eq!(refusal(hostless.readback_in_seat(&id).await), not_found);
    assert_eq!(
        refusal(hostless.readback_for_work_in_seat(&plan.id).await),
        not_found
    );

    // A principal has no seat: the host is asked nothing, and it reads as
    // any party with no part.
    let asked = rig.host.asks();
    let principal = rig.unbound().bound_to(
        WorkActor::host_principal(WorkOwnerKey::principal("release-office").unwrap()).unwrap(),
    );
    assert_eq!(refusal(principal.readback_in_seat(&id).await), not_found);
    assert_eq!(rig.host.asks(), asked);
}

async fn opening_requires_visible_held_work(kind: StoreKind) {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    let rig = Rig::on(kind);
    rig.graph.opt_into_named_audiences().await.unwrap();
    let item = rig.held_item(&member("liaison"), "review plan").await;
    let audience = WorkAudience::new("review").unwrap();
    let host = rig
        .graph()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    host.set_audience(
        None,
        None,
        item.id.clone(),
        item.revision,
        Some(audience.clone()),
    )
    .await
    .unwrap();
    let holder = rig.as_actor("liaison", 3);
    let outside = holder.for_item_reader(&WorkGraphAudienceGrant::outside_every_audience());
    for id in [item.id.clone(), WorkItemId::generated()] {
        let request = rig.request(WorkRegisterInput::open(id));
        assert_eq!(
            refusal(outside.input(request.clone()).await),
            WorkRegisterRefusal::WorkNotHeld
        );
        assert!(
            rig.register
                .register_input(REALM, &namespace(), &party("liaison", 3), &request.key)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(rig.steps().await, 0);
    let inside = holder.for_item_reader(&WorkGraphAudienceGrant::member_of([audience]));
    committed(
        inside
            .input(rig.request(WorkRegisterInput::open(item.id)))
            .await,
    );
    assert_eq!(rig.steps().await, 1);
}

async fn a_register_checks_the_item_reader_only_inside_a_current_hold(kind: StoreKind) {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    let seated = Seated::on(kind).await;
    let rig = &seated.rig;
    rig.graph.opt_into_named_audiences().await.unwrap();
    let audience = WorkAudience::new("handoff-review").unwrap();
    let host = rig
        .graph()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    let plan = &seated.plan.id;
    let reader = WorkGraphAudienceGrant::outside_every_audience();
    let original = seated.stored().await;
    let steps = rig.steps().await;
    let request = rig.request(WorkRegisterInput::name(
        seated.responsibility.clone(),
        original.version,
        to("late-reviewer"),
        WorkParticipantRole::Consulted,
    ));
    for (decline, expected) in [
        (true, WorkRegisterRefusal::AuthorityNotLive),
        (false, WorkRegisterRefusal::ResponsibilityNotFound),
    ] {
        rig.host.seat("late-reviewer", 1);
        if decline {
            rig.host.before_hold(|host| host.unseat("late-reviewer"));
        }
        let service = rig
            .interleaved(
                Some(RegisterCommitChange::SetAudience(
                    plan.clone(),
                    audience.clone(),
                )),
                None,
            )
            .bound_to(actor("liaison", 3))
            .for_item_reader(&reader);
        let holds = rig.host.holds();
        assert_eq!(refusal(service.input(request.clone()).await), expected);
        assert_eq!(rig.host.holds(), holds + 1, "the step reached its hold");
        assert_eq!(seated.stored().await, original);
        assert_eq!(rig.steps().await, steps);
        assert_eq!(
            rig.register
                .register_input(REALM, &namespace(), &party("liaison", 3), &request.key)
                .await
                .unwrap(),
            None
        );
        let hidden = host.get(None, None, plan.clone()).await.unwrap();
        host.set_audience(None, None, plan.clone(), hidden.revision, None)
            .await
            .unwrap();
    }
    let receipt = committed(
        rig.as_actor("liaison", 3)
            .for_item_reader(&reader)
            .input(request)
            .await,
    );
    assert_eq!(receipt.responsibility_version, original.version + 1);
}

/// The winning proposal names the delegated work. The losing step names
/// only visible work, so both stores reach their real KeyRecorded branch.
/// The result must depend on the winning receipt and the current reader.
async fn a_recorded_register_key_answers_only_for_the_receipt_its_caller_can_read(kind: StoreKind) {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    let seated = Seated::on(kind).await;
    let rig = &seated.rig;
    rig.graph.opt_into_named_audiences().await.unwrap();
    let audience = WorkAudience::new("migration-review").unwrap();
    let host = rig
        .graph()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    let child = host
        .get(None, None, seated.migration.id.clone())
        .await
        .unwrap();
    host.set_audience(None, None, child.id, child.revision, Some(audience.clone()))
        .await
        .unwrap();
    let member = WorkGraphAudienceGrant::member_of([audience]);
    let nonmember = WorkGraphAudienceGrant::outside_every_audience();
    let inside = rig.as_actor("liaison", 3).for_item_reader(&member);
    let outside = rig.as_actor("liaison", 3).for_item_reader(&nonmember);
    let id = &seated.responsibility;
    for (same_input, entitled) in [(true, true), (false, true), (false, false)] {
        let reader = if entitled { &member } else { &nonmember };
        let before = seated.stored().await;
        let steps = rig.steps().await;
        let winner = rig.request(
            WorkRegisterInput::propose(
                id.clone(),
                before.version,
                scope(&["release.cut"]),
                "Review the migration?",
            )
            .affecting(vec![seated.migration.id.clone()]),
        );
        let other = WorkRegisterRequest::new(
            winner.key.clone(),
            WorkRegisterInput::name(
                id.clone(),
                before.version,
                to("outsider"),
                WorkParticipantRole::Informed,
            ),
        );
        let contender = if same_input { &winner } else { &other };
        let race = rig
            .interleaved(
                Some(RegisterCommitChange::CompetingInput(Box::new((
                    inside.clone(),
                    winner.clone(),
                )))),
                None,
            )
            .bound_to(actor("liaison", 3))
            .for_item_reader(reader);
        let result = race.input(contender.clone()).await;
        let receipt = rig
            .register
            .register_input(REALM, &namespace(), &party("liaison", 3), &winner.key)
            .await
            .unwrap()
            .expect("the real store recorded the winning input");
        assert_eq!(receipt.step, WorkRegisterStep::Propose);
        assert!(receipt.proposal_id.is_some());
        let replay = WorkRegisterOutcome::Replayed { receipt };
        let conflict = WorkRegisterOutcome::Conflict {
            input_key: winner.key.clone(),
            step: WorkRegisterStep::Propose,
        };
        if same_input {
            assert_eq!(result.unwrap(), replay);
        } else if entitled {
            assert_eq!(result.unwrap(), conflict);
        } else {
            assert_eq!(refusal(result), WorkRegisterRefusal::ResponsibilityNotFound);
        }
        // Retry through the ordinary lookup, including while excluded from
        // only the proposal's affected work. Neither refusal consumes a key.
        assert_eq!(
            refusal(outside.input(winner.clone()).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
        assert_eq!(
            refusal(outside.input(other.clone()).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
        assert_eq!(inside.input(winner).await.unwrap(), replay);
        assert_eq!(inside.input(other).await.unwrap(), conflict);
        assert_eq!(seated.stored().await.version, before.version + 1);
        assert_eq!(rig.steps().await, steps + 1);
    }
}

/// The receipt of an open names no later delegation. The optional full
/// read can be withheld without withholding a receipt the caller can read.
async fn a_later_hidden_delegation_does_not_hide_the_open_receipt(kind: StoreKind) {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    let rig = Rig::on(kind);
    let work = rig.held_item(&member("liaison"), "release plan").await;
    let child = rig.held_item(&member("worker"), "migration").await;
    rig.part_of(&child, &work).await;
    let liaison = rig.as_actor("liaison", 3);
    let open = rig.request(WorkRegisterInput::open(work.id.clone()));
    let first = committed(liaison.input(open.clone()).await);
    let delegate = rig.request(WorkRegisterInput::delegate(
        first.responsibility_id.clone(),
        first.responsibility_version,
        child.id.clone(),
        to("worker"),
    ));
    let delegated = committed(liaison.input(delegate.clone()).await);
    assert!(delegated.child_id.is_some());
    rig.graph.opt_into_named_audiences().await.unwrap();
    let audience = WorkAudience::new("migration-review").unwrap();
    let host = rig
        .graph()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    let child = host.get(None, None, child.id).await.unwrap();
    host.set_audience(None, None, child.id, child.revision, Some(audience.clone()))
        .await
        .unwrap();
    let inside = liaison.for_item_reader(&WorkGraphAudienceGrant::member_of([audience]));
    let outside = liaison.for_item_reader(&WorkGraphAudienceGrant::outside_every_audience());
    let steps = rig.steps().await;
    assert_eq!(
        refusal(outside.readback(&first.responsibility_id).await),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    assert_eq!(
        refusal(outside.input(delegate.clone()).await),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    assert_eq!(
        inside.input(delegate).await.unwrap(),
        WorkRegisterOutcome::Replayed { receipt: delegated }
    );
    let full = crate::handle_work_register_tools_call(
        &outside,
        "workgraph_register_open",
        &serde_json::json!({
            "work_id": work.id, "input_key": open.key, "answer": "full",
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        full,
        serde_json::json!({ "outcome": "replayed", "receipt": first })
    );
    assert_eq!(rig.steps().await, steps);
}

async fn a_failed_optional_register_read_preserves_an_entitled_receipt(kind: StoreKind) {
    let rig = Rig::on(kind);
    let work = rig.held_item(&member("liaison"), "release plan").await;
    let key = rig.key();
    let args = serde_json::json!({"work_id": work.id, "input_key": &key, "answer": "full"});
    let steps = rig.steps().await;
    let unavailable = || {
        rig.interleaved(None, Some(RegisterReadChange::ProposalsUnavailable))
            .bound_to(actor("liaison", 3))
    };
    let fresh =
        crate::handle_work_register_tools_call(&unavailable(), "workgraph_register_open", &args)
            .await
            .unwrap();
    let first = rig
        .register
        .register_input(REALM, &namespace(), &party("liaison", 3), &key)
        .await
        .unwrap()
        .expect("the new input committed");
    assert_eq!(
        fresh,
        serde_json::json!({"outcome": "committed", "receipt": &first})
    );
    let retry =
        crate::handle_work_register_tools_call(&unavailable(), "workgraph_register_open", &args)
            .await
            .unwrap();
    assert_eq!(
        retry,
        serde_json::json!({"outcome": "replayed", "receipt": &first})
    );
    assert_eq!(rig.steps().await, steps + 1);
}

async fn a_full_open_replay_rechecks_the_receipt_if_the_reader_loses_its_seat(kind: StoreKind) {
    let rig = Rig::on(kind);
    let work = rig.held_item(&member("liaison"), "release plan").await;
    let open = rig.request(WorkRegisterInput::open(work.id.clone()));
    let first = committed(rig.as_actor("liaison", 3).input(open.clone()).await);
    let steps = rig.steps().await;
    let reader = rig
        .interleaved(
            None,
            Some(RegisterReadChange::ReseatOnFinalLookup(rig.host.clone())),
        )
        .bound_to(actor("liaison", 3));
    let result = crate::handle_work_register_tools_call(
        &reader,
        "workgraph_register_open",
        &serde_json::json!({
            "work_id": work.id, "input_key": open.key, "answer": "full",
        }),
    )
    .await;
    assert!(matches!(
        result,
        Err(crate::WorkRegisterToolError::Refused(
            WorkRegisterRefusal::ResponsibilityNotFound
        ))
    ));
    assert_eq!(rig.steps().await, steps);
    rig.host.seat("liaison", 3);
    assert_eq!(
        rig.as_actor("liaison", 3).input(open).await.unwrap(),
        WorkRegisterOutcome::Replayed { receipt: first }
    );
}

async fn a_full_register_read_rechecks_its_version_and_the_readers_seat(kind: StoreKind) {
    let seated = Seated::on(kind).await;
    let rig = &seated.rig;
    let id = &seated.responsibility;
    let plan = &seated.plan.id;
    let read = |service: WorkRegisterService, by_work| async move {
        if by_work {
            service.readback_for_work(plan).await
        } else {
            service.readback(id).await
        }
    };
    for (by_work, participant) in [(false, "first-reviewer"), (true, "second-reviewer")] {
        let before = seated.stored().await;
        rig.host.seat(participant, 1);
        let writer = rig.as_actor("liaison", 3);
        let request = rig.request(WorkRegisterInput::name(
            id.clone(),
            before.version,
            to(participant),
            WorkParticipantRole::Consulted,
        ));
        let changed = rig.interleaved(
            None,
            Some(RegisterReadChange::Submit(Box::new((writer, request)))),
        );
        assert!(matches!(
            read(changed.bound_to(actor("liaison", 3)), by_work).await,
            Err(WorkRegisterError::Graph(WorkGraphError::Conflict(_)))
        ));
        let latest = read(rig.as_actor("liaison", 3), by_work).await.unwrap();
        assert_eq!(latest.responsibility.version, before.version + 1);
        assert!(
            latest
                .responsibility
                .role_of(&party(participant, 1))
                .is_some()
        );

        let moved = rig.interleaved(
            None,
            Some(RegisterReadChange::ReseatOnFinalLookup(rig.host.clone())),
        );
        assert_eq!(
            refusal(read(moved.bound_to(actor("liaison", 3)), by_work).await),
            WorkRegisterRefusal::ResponsibilityNotFound,
        );
        assert_eq!(seated.stored().await, latest.responsibility);
        rig.host.seat("liaison", 3);
    }
}

async fn a_register_with_a_hidden_delegation_is_not_a_childless_register(kind: StoreKind) {
    use crate::{WorkAudience, WorkGraphAudienceGrant};

    let seated = Seated::on(kind).await;
    let rig = &seated.rig;
    rig.graph.opt_into_named_audiences().await.unwrap();
    let audience = WorkAudience::new("migration-review").unwrap();
    let host = rig
        .graph()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    let liaison = rig.as_actor("liaison", 3);
    let inside = liaison.for_item_reader(&WorkGraphAudienceGrant::member_of([audience.clone()]));
    let outside = liaison.for_item_reader(&WorkGraphAudienceGrant::outside_every_audience());
    let id = &seated.responsibility;
    let plan = &seated.plan.id;
    let full = outside.readback(id).await.unwrap();
    assert_eq!(full.delegated.len(), 1);
    assert_eq!(full.delegated[0].work, seated.migration.id);
    assert_eq!(outside.readback_for_work(plan).await.unwrap(), full);

    let empty = rig
        .held_item(&member("liaison"), "work with no delegation")
        .await;
    let opened = committed(
        liaison
            .input(rig.request(WorkRegisterInput::open(empty.id.clone())))
            .await,
    );
    let child = host
        .get(None, None, seated.migration.id.clone())
        .await
        .unwrap();
    host.set_audience(None, None, child.id, child.revision, Some(audience))
        .await
        .unwrap();

    // Only the child changed audience, not the reader's seat, register role or parent work.
    assert_eq!(inside.readback(id).await.unwrap(), full);
    assert_eq!(inside.readback_for_work(plan).await.unwrap(), full);
    assert_eq!(
        outside
            .succession_for_work(plan)
            .await
            .unwrap()
            .responsibility,
        *id
    );
    let absent = WorkRegisterRefusal::ResponsibilityNotFound;
    assert_eq!(refusal(outside.readback(id).await), absent);
    assert_eq!(refusal(outside.readback_for_work(plan).await), absent);

    let childless = outside.readback(&opened.responsibility_id).await.unwrap();
    assert!(childless.delegated.is_empty());
    assert_eq!(
        outside.readback_for_work(&empty.id).await.unwrap(),
        childless
    );
}

/// A read is made for a member in the seat the host seats it in NOW, and
/// the judgement is the service's, so it holds for every surface: a service
/// kept from a seat the member has left (a copy a host or a tool surface
/// still holds) reads exactly what a party with no part reads, by the
/// responsibility's id, by its work and through the read tool; so does one
/// whose member the host seats nowhere, and one with no host answers
/// installed. The seat is judged before any record is read: while the host
/// cannot read its roster every member's read answers `authority_not_known`,
/// whatever it names. A principal has no seat and is asked nothing.
async fn a_service_kept_from_a_seat_the_member_left_reads_as_no_part(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let kept = rig.as_actor("liaison", 3);
    let opened = committed(
        kept.input(rig.request(WorkRegisterInput::open(plan.id.clone())))
            .await,
    );
    let id = opened.responsibility_id.clone();
    let by_tool = |service: WorkRegisterService| {
        let arguments = serde_json::json!({ "responsibility_id": id });
        async move {
            crate::handle_work_register_tools_call(&service, "workgraph_register_read", &arguments)
                .await
                .map_err(|error| error.refusal().cloned())
        }
    };
    let succession_by_tool = |service: WorkRegisterService| {
        let arguments = serde_json::json!({ "work_id": plan.id });
        async move {
            crate::handle_work_register_tools_call(
                &service,
                "workgraph_register_succession",
                &arguments,
            )
            .await
            .map_err(|error| error.refusal().cloned())
        }
    };
    let not_found = WorkRegisterRefusal::ResponsibilityNotFound;

    assert!(kept.readback(&id).await.is_ok());
    assert!(kept.readback_for_work(&plan.id).await.is_ok());
    assert!(by_tool(kept.clone()).await.is_ok());
    assert!(kept.succession_for_work(&plan.id).await.is_ok());
    assert!(succession_by_tool(kept.clone()).await.is_ok());
    // What a party with no part reads, in the seat the host seats it in.
    let stranger = rig.as_actor("outsider", 2);
    assert_eq!(refusal(stranger.readback(&id).await), not_found);
    assert_eq!(
        refusal(stranger.succession_for_work(&plan.id).await),
        not_found
    );

    // The host moves the member to another seat.
    rig.host.seat("liaison", 4);
    assert_eq!(refusal(kept.readback(&id).await), not_found);
    assert_eq!(refusal(kept.readback_for_work(&plan.id).await), not_found);
    assert_eq!(by_tool(kept.clone()).await, Err(Some(not_found.clone())));
    // The succession read is a read of the register too: the kept service
    // learns neither the responsibility's id nor its version.
    assert_eq!(refusal(kept.succession_for_work(&plan.id).await), not_found);
    assert_eq!(
        succession_by_tool(kept.clone()).await,
        Err(Some(not_found.clone()))
    );
    // The seat the member sits in now takes no part either: the name alone
    // makes no successor.
    assert_eq!(
        refusal(rig.as_actor("liaison", 4).readback(&id).await),
        not_found
    );

    // The host seats the member nowhere.
    rig.host.unseat("liaison");
    assert_eq!(refusal(kept.readback(&id).await), not_found);
    assert_eq!(by_tool(kept.clone()).await, Err(Some(not_found.clone())));
    assert_eq!(refusal(kept.succession_for_work(&plan.id).await), not_found);

    // The host seats the member in that very seat again.
    rig.host.seat("liaison", 3);
    assert!(kept.readback(&id).await.is_ok());
    assert!(by_tool(kept.clone()).await.is_ok());
    assert!(kept.succession_for_work(&plan.id).await.is_ok());

    // The host cannot read its roster: no record is read for any member,
    // whatever the read names.
    rig.host.set_unreadable(true);
    let not_known = WorkRegisterRefusal::AuthorityNotKnown;
    assert_eq!(refusal(kept.readback(&id).await), not_known);
    assert_eq!(refusal(kept.readback_for_work(&plan.id).await), not_known);
    assert_eq!(refusal(stranger.readback(&id).await), not_known);
    assert_eq!(refusal(kept.succession_for_work(&plan.id).await), not_known);
    // The succession read of a member with no part answers the same for
    // work a responsibility stands for and for work none stands for: it
    // tells nothing about either.
    assert_eq!(
        refusal(stranger.succession_for_work(&plan.id).await),
        not_known
    );
    assert_eq!(
        refusal(
            stranger
                .succession_for_work(&WorkItemId::new("work_no_such").unwrap())
                .await
        ),
        not_known
    );
    assert_eq!(
        refusal(
            stranger
                .readback(&WorkResponsibilityId::new("resp_no_such").unwrap())
                .await
        ),
        not_known
    );
    assert_eq!(by_tool(kept.clone()).await, Err(Some(not_known)));
    rig.host.set_unreadable(false);
    assert!(kept.readback(&id).await.is_ok());

    // No host answers installed: a member's seat cannot be judged, and
    // nothing is read.
    let hostless =
        WorkRegisterService::new(rig.graph(), rig.register.clone()).bound_to(actor("liaison", 3));
    assert_eq!(refusal(hostless.readback(&id).await), not_found);
    assert_eq!(
        refusal(hostless.readback_for_work(&plan.id).await),
        not_found
    );
    assert_eq!(
        refusal(hostless.succession_for_work(&plan.id).await),
        not_found
    );

    // A principal has no seat: the host is asked nothing, and it reads as
    // any party with no part.
    let asked = rig.host.asks();
    let principal = rig.unbound().bound_to(
        WorkActor::host_principal(WorkOwnerKey::principal("release-office").unwrap()).unwrap(),
    );
    assert_eq!(refusal(principal.readback(&id).await), not_found);
    assert_eq!(rig.host.asks(), asked);
}

/// A take-over asks the host for the use of the succession it stands on,
/// after the host answered that the party succeeds and before anything is
/// taken over, and is made only where the host answers that the use is
/// written. A use the host's record refuses, and a host that serves none,
/// are `authority_not_live`; a use the host cannot answer for is
/// `authority_not_known`; each with nothing written and no commit tried.
/// A take-over at an earlier version asks no use. The commit is held on
/// the used succession, and the tenure it closes records the generation
/// the take-over was made on.
async fn a_take_over_is_made_only_on_a_use_the_host_wrote_first(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let plan = seated.plan.id.clone();
    let earlier = party("liaison", 3);
    let later = party("liaison", 9);
    seated.rig.host.seat("liaison", 9);
    seated
        .rig
        .host
        .succeed(&plan, earlier.clone(), later.clone());
    let take_over = |version| WorkRegisterInput::take_over(plan.clone(), version);

    // The host's record refuses the use, the host serves none, or it
    // cannot say.
    let not_made = [
        WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::NoSuchRow),
        WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::AlreadyUsed),
        WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::ReleaseOwed),
        WorkSuccessionUseAnswer::NotServed,
        WorkSuccessionUseAnswer::NotKnown,
    ];
    for answer in not_made {
        let uses = seated.rig.host.uses_asked();
        let holds = seated.rig.host.holds();
        seated.rig.host.next_use(NextUse::Answers(answer));
        let told = seated
            .refused("liaison", 9, take_over(seated.version))
            .await;
        let expected = if answer == WorkSuccessionUseAnswer::NotKnown {
            WorkRegisterRefusal::AuthorityNotKnown
        } else {
            WorkRegisterRefusal::AuthorityNotLive
        };
        assert_eq!(told, expected, "{answer:?}");
        assert_eq!(seated.rig.host.uses_asked(), uses + 1, "{answer:?}");
        assert_eq!(
            seated.rig.host.holds(),
            holds,
            "{answer:?}: no commit was tried"
        );
        assert!(
            !seated.rig.host.used_now(&plan, &earlier, &later),
            "{answer:?}"
        );
    }

    // An earlier version: refused by the version, and no use is asked.
    let uses = seated.rig.host.uses_asked();
    assert_eq!(
        seated
            .refused("liaison", 9, take_over(seated.version - 1))
            .await,
        WorkRegisterRefusal::StaleRegisterVersion {
            expected: seated.version - 1,
            current: seated.version,
        }
    );
    assert_eq!(seated.rig.host.uses_asked(), uses);

    // The use is written, then the take-over is made: at the hold the
    // host's record holds the use already.
    let at_hold = Arc::new(Mutex::new(None));
    let seen = at_hold.clone();
    let row = (plan.clone(), earlier.clone(), later.clone());
    seated.rig.host.before_hold(move |host| {
        *seen.lock().unwrap() = Some(host.used_now(&row.0, &row.1, &row.2));
    });
    let asked = seated.rig.host.asks();
    let work = plan.clone();
    seated
        .by("liaison", 9, |_, version| {
            WorkRegisterInput::take_over(work, version)
        })
        .await;
    assert_eq!(*at_hold.lock().unwrap(), Some(true));
    assert_eq!(
        seated.rig.host.questions()[asked..],
        ["succession", "use"],
        "the succession, then its use, and nothing else"
    );
    assert_eq!(
        seated.rig.host.last_held(),
        vec![WorkRegisterHostAnswer::Succession {
            work: plan.clone(),
            earlier: earlier.clone(),
            later: later.clone(),
            generation: SUCCESSION_GENERATION,
        }]
    );
    let stored = seated.stored().await;
    assert_eq!(stored.responsible, later);
    assert_eq!(
        stored
            .predecessors
            .iter()
            .map(|tenure| (tenure.party.clone(), tenure.succession_generation))
            .collect::<Vec<_>>(),
        vec![(earlier, Some(SUCCESSION_GENERATION))]
    );
}

/// Make real receipts under two different owners in the same unrestricted
/// graph. Each altered receipt changes only the component being checked.
async fn an_unrestricted_receipt_still_requires_its_named_records(kind: StoreKind) {
    async fn receipts(rig: &Rig, label: &str) -> (WorkRegisterReceipt, WorkRegisterReceipt) {
        let work = rig.held_item(&member("liaison"), label).await;
        let child = rig.held_item(&member("worker"), "child").await;
        rig.part_of(&child, &work).await;
        let liaison = rig.as_actor("liaison", 3);
        let chair = rig.as_actor("chair", 5);
        let opened = committed(
            liaison
                .input(rig.request(WorkRegisterInput::open(work.id.clone())))
                .await,
        );
        let id = opened.responsibility_id;
        let delegated = committed(
            liaison
                .input(rig.request(WorkRegisterInput::delegate(
                    id.clone(),
                    opened.responsibility_version,
                    child.id,
                    to("worker"),
                )))
                .await,
        );
        rig.host
            .grant(party("chair", 5), &work.id, scope(&["release.cut"]));
        let bound = committed(
            liaison
                .input(rig.request(WorkRegisterInput::bind_decider(
                    id.clone(),
                    delegated.responsibility_version,
                    to("chair"),
                    scope(&["release.cut"]),
                )))
                .await,
        );
        let mut last = bound;
        for question in ["Ready?", "Still ready?"] {
            let proposal = committed(
                liaison
                    .input(rig.request(WorkRegisterInput::propose(
                        id.clone(),
                        last.responsibility_version,
                        scope(&["release.cut"]),
                        question,
                    )))
                    .await,
            );
            let mut input = WorkRegisterInput::rule(
                id.clone(),
                proposal.responsibility_version,
                proposal.proposal_id.unwrap(),
                WorkVerdict::Approved,
                "Ready.",
            );
            if let Some(previous) = last.ruling_id {
                input = input.superseding(previous);
            }
            last = committed(chair.input(rig.request(input)).await);
        }
        (delegated, last)
    }

    let rig = Rig::on(kind);
    let (delegation, ruling) = receipts(&rig, "first plan").await;
    let (other_delegation, other_ruling) = receipts(&rig, "second plan").await;
    let liaison = rig.as_actor("liaison", 3);
    let chair = rig.as_actor("chair", 5);
    liaison.require_replay_reader(&delegation).await.unwrap();
    chair.require_replay_reader(&ruling).await.unwrap();
    assert!(ruling.ruling_id.is_some() && ruling.supersedes.is_some());
    for child_id in [
        WorkResponsibilityId::generated(),
        other_delegation.child_id.unwrap(),
    ] {
        let row = WorkRegisterReceipt {
            child_id: Some(child_id),
            ..delegation.clone()
        };
        assert_eq!(
            refusal(liaison.require_replay_reader(&row).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
    }
    for proposal_id in [
        WorkProposalId::generated(),
        other_ruling.proposal_id.unwrap(),
    ] {
        let row = WorkRegisterReceipt {
            proposal_id: Some(proposal_id),
            ..ruling.clone()
        };
        assert_eq!(
            refusal(chair.require_replay_reader(&row).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
    }
    for id in [WorkRulingId::generated(), other_ruling.ruling_id.unwrap()] {
        for row in [
            WorkRegisterReceipt {
                ruling_id: Some(id.clone()),
                ..ruling.clone()
            },
            WorkRegisterReceipt {
                supersedes: Some(id),
                ..ruling.clone()
            },
        ] {
            assert_eq!(
                refusal(chair.require_replay_reader(&row).await),
                WorkRegisterRefusal::ResponsibilityNotFound
            );
        }
    }
}

/// A different key wins after the successor prepared its input. The host's
/// hold still stands in both cases; only the winning register differs.
async fn a_losing_take_over_reads_only_the_version_its_held_succession_covers(kind: StoreKind) {
    for changed_predecessor in [false, true] {
        let seated = Seated::on(kind).await;
        let rig = &seated.rig;
        let work = &seated.plan.id;
        let earlier = party("liaison", 3);
        let loser = party("outsider", 2);
        rig.host.succeed(work, earlier.clone(), loser.clone());
        let (writer, winner) = if changed_predecessor {
            rig.host.succeed(work, earlier, party("reviewer", 1));
            (
                rig.as_actor("reviewer", 1),
                WorkRegisterInput::take_over(work.clone(), seated.version),
            )
        } else {
            (
                rig.as_actor("liaison", 3),
                WorkRegisterInput::propose(
                    seated.responsibility.clone(),
                    seated.version,
                    scope(&["release.cut"]),
                    "Review the plan?",
                ),
            )
        };
        let race = rig
            .interleaved(
                Some(RegisterCommitChange::AdvanceVersion(vec![(
                    writer,
                    rig.request(winner),
                )])),
                None,
            )
            .bound_to(actor("outsider", 2));
        let request = rig.request(WorkRegisterInput::take_over(work.clone(), seated.version));
        let key = request.key.clone();
        let before = rig.steps().await;
        let refused = refusal(race.input(request).await);
        let stored = seated.stored().await;
        assert_eq!(stored.version, seated.version + 1);
        assert!(stored.role_of(&loser).is_none());
        assert_eq!(
            refused,
            if changed_predecessor {
                WorkRegisterRefusal::ResponsibilityNotFound
            } else {
                WorkRegisterRefusal::StaleRegisterVersion {
                    expected: seated.version,
                    current: stored.version,
                }
            }
        );
        assert_eq!(
            rig.steps().await,
            before + 1,
            "only the winning key wrote a step"
        );
        assert!(
            rig.register
                .register_input(REALM, &namespace(), &loser, &key)
                .await
                .unwrap()
                .is_none()
        );
    }
}

/// The holder matches the original one again, but the exact succession the
/// losing input held has already been used to transfer this responsibility.
async fn a_losing_take_over_does_not_read_a_version_on_a_spent_generation(kind: StoreKind) {
    let seated = Seated::on(kind).await;
    let rig = &seated.rig;
    let work = &seated.plan.id;
    let earlier = party("liaison", 3);
    let later = party("outsider", 2);
    rig.host.succeed(work, earlier.clone(), later.clone());
    rig.host.succeed(work, later.clone(), earlier.clone());
    let take = |version| rig.request(WorkRegisterInput::take_over(work.clone(), version));
    let losing = take(seated.version);
    let losing_key = losing.key.clone();
    let writes = vec![
        (rig.as_actor("outsider", 2), take(seated.version)),
        (rig.as_actor("liaison", 3), take(seated.version + 1)),
    ];
    let before = rig.steps().await;
    let race = rig
        .interleaved(Some(RegisterCommitChange::AdvanceVersion(writes)), None)
        .bound_to(actor("outsider", 2));
    assert_eq!(
        refusal(race.input(losing).await),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    let stored = seated.stored().await;
    assert_eq!(stored.version, seated.version + 2);
    assert_eq!(stored.responsible, earlier);
    assert!(stored.role_of(&later).is_none());
    let [.., outward, back] = stored.predecessors.as_slice() else {
        panic!("both transfers must be recorded");
    };
    assert_eq!(outward.party, earlier);
    assert_eq!(outward.succession_generation, Some(SUCCESSION_GENERATION));
    assert_eq!(back.party, later);
    assert_eq!(rig.steps().await, before + 2);
    assert!(
        rig.register
            .register_input(REALM, &namespace(), &later, &losing_key)
            .await
            .unwrap()
            .is_none()
    );
}

/// A use that was written for a take-over that was never made (its answer
/// was lost) is not asked again: the same party still reads the version it
/// must name and completes the take-over with no second use. A used
/// succession whose take-over the register holds is spent: it gives
/// nothing after the work went back to the earlier party. The register
/// tells the two apart from its own record, by the work, the two parties
/// and the generation: a used succession of the same generation to
/// ANOTHER party, whose take-over was never made, is still completed.
async fn a_written_use_is_completed_once_and_a_spent_succession_gives_nothing(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let plan = seated.plan.id.clone();
    let liaison = party("liaison", 3);
    let outsider = party("outsider", 2);
    seated
        .rig
        .host
        .succeed(&plan, liaison.clone(), outsider.clone());
    let take_over = |version| WorkRegisterInput::take_over(plan.clone(), version);

    // The use is written and its answer is lost: nothing is taken over.
    seated.rig.host.next_use(NextUse::WrittenAndNotKnown);
    assert_eq!(
        seated
            .refused("outsider", 2, take_over(seated.version))
            .await,
        WorkRegisterRefusal::AuthorityNotKnown
    );
    assert!(seated.rig.host.used_now(&plan, &liaison, &outsider));
    // The party still reads what it must name, on the used succession.
    let found = seated
        .rig
        .as_actor("outsider", 2)
        .succession_for_work(&plan)
        .await
        .unwrap();
    assert_eq!(found.responsibility, id);
    assert_eq!(found.version, seated.version);
    // The same input again: made, and no second use is asked.
    let uses = seated.rig.host.uses_asked();
    let work = plan.clone();
    seated
        .by("outsider", 2, |_, version| {
            WorkRegisterInput::take_over(work, version)
        })
        .await;
    assert_eq!(seated.rig.host.uses_asked(), uses);
    assert_eq!(seated.stored().await.responsible, outsider);

    // The work goes back to the earlier party, by a succession of its own.
    seated
        .rig
        .host
        .succeed(&plan, outsider.clone(), liaison.clone());
    let work = plan.clone();
    seated
        .by("liaison", 3, |_, version| {
            WorkRegisterInput::take_over(work, version)
        })
        .await;
    assert_eq!(seated.stored().await.responsible, liaison);

    // The first succession is still in the host's record, used, and the
    // register holds the take-over made on it: it is spent. No use is
    // asked, and the party reads nothing by it.
    let uses = seated.rig.host.uses_asked();
    assert_eq!(
        seated
            .refused("outsider", 2, take_over(seated.version))
            .await,
        WorkRegisterRefusal::NotTheSuccessor
    );
    assert_eq!(seated.rig.host.uses_asked(), uses);
    assert_eq!(
        refusal(
            seated
                .rig
                .as_actor("outsider", 2)
                .succession_for_work(&plan)
                .await
        ),
        WorkRegisterRefusal::ResponsibilityNotFound
    );

    // A used succession of the same generation to another party, whose
    // take-over was never made, is not that one: it is completed.
    seated.rig.host.seat("newcomer", 8);
    let newcomer = party("newcomer", 8);
    seated
        .rig
        .host
        .succeed(&plan, liaison.clone(), newcomer.clone());
    seated.rig.host.next_use(NextUse::WrittenAndNotKnown);
    assert_eq!(
        seated
            .refused("newcomer", 8, take_over(seated.version))
            .await,
        WorkRegisterRefusal::AuthorityNotKnown
    );
    let uses = seated.rig.host.uses_asked();
    let work = plan.clone();
    seated
        .by("newcomer", 8, |_, version| {
            WorkRegisterInput::take_over(work, version)
        })
        .await;
    assert_eq!(seated.rig.host.uses_asked(), uses);
    let stored = seated.stored().await;
    assert_eq!(stored.responsible, newcomer);
    assert_eq!(
        stored
            .predecessors
            .iter()
            .map(|tenure| (tenure.party.clone(), tenure.succession_generation))
            .collect::<Vec<_>>(),
        vec![
            (liaison.clone(), Some(SUCCESSION_GENERATION)),
            (outsider, Some(SUCCESSION_GENERATION)),
            (liaison, Some(SUCCESSION_GENERATION)),
        ]
    );
}

/// A tenure with no recorded use is stored without the member, as it was
/// stored before take-overs recorded one, and reads as "no use recorded":
/// never as a use of generation 0, or of any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tenure_with_no_recorded_use_is_stored_as_it_was_and_is_a_use_of_no_generation() {
    let until = chrono::DateTime::parse_from_rfc3339("2026-01-05T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let unrecorded = WorkResponsibilityTenure {
        party: party("liaison", 3),
        until,
        succession_generation: None,
    };
    let text = serde_json::to_string(&unrecorded).unwrap();
    assert!(!text.contains("succession_generation"), "{text}");
    let read: WorkResponsibilityTenure = serde_json::from_str(&text).unwrap();
    assert_eq!(read, unrecorded);
    assert_eq!(read.succession_generation, None);
    assert_eq!(serde_json::to_string(&read).unwrap(), text);

    let recorded = WorkResponsibilityTenure {
        succession_generation: Some(4),
        ..unrecorded.clone()
    };
    let text = serde_json::to_string(&recorded).unwrap();
    let read: WorkResponsibilityTenure = serde_json::from_str(&text).unwrap();
    assert_eq!(read, recorded);
    assert_eq!(
        serde_json::to_value(&recorded).unwrap()["succession_generation"],
        4
    );

    // The liaison answers for the plan again after the outsider did. The
    // tenure the outsider's take-over closed records no generation.
    let seated = Seated::on(StoreKind::Memory).await;
    let outsider = party("outsider", 2);
    let mut responsibility = seated.stored().await;
    assert_eq!(responsibility.responsible, party("liaison", 3));
    responsibility.predecessors = vec![
        unrecorded,
        WorkResponsibilityTenure {
            party: outsider.clone(),
            until,
            succession_generation: None,
        },
    ];
    for generation in [0, 1, 4] {
        assert!(
            !taken_on(&responsibility, &outsider, generation),
            "no use recorded is a use of generation {generation}"
        );
    }
    responsibility.predecessors[0].succession_generation = Some(4);
    assert!(taken_on(&responsibility, &outsider, 4));
    assert!(!taken_on(&responsibility, &outsider, 0));
    assert!(!taken_on(&responsibility, &outsider, 5));
    assert!(!taken_on(&responsibility, &party("analyst", 7), 4));
}

/// Run every listed row on the Memory stores and on the SQLite store: one
/// test per row and store, named `on_memory::<row>` and `on_sqlite::<row>`.
/// A row that is not listed here runs on neither, so a new row is added to
/// the list below.
macro_rules! register_rows {
    ($($row:ident),* $(,)?) => {
        mod on_memory {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                async fn $row() {
                    super::$row(super::StoreKind::Memory).await;
                }
            )*
        }

        #[cfg(not(target_arch = "wasm32"))]
        mod on_sqlite {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                async fn $row() {
                    super::$row(super::StoreKind::Sqlite).await;
                }
            )*
        }
    };
}

register_rows!(
    operator_instruction_origin_requires_the_exact_message_on_write_and_read,
    operator_instruction_origin_binds_one_message_to_the_proposal,
    operator_instruction_citation_without_lookup_refuses_only_the_citation,
    operator_instruction_citation_requires_the_source_owners_current_read,
    operator_instruction_citation_requires_the_recorded_approval,
    operator_instruction_citation_rechecks_host_validity_without_changing_the_decision,
    operator_instruction_context_binds_one_action_in_the_source_session,
    decision_digest_for_action_keeps_the_decider_and_omits_prose,
    decision_digest_for_action_counts_rejections_beyond_the_byte_limit,
    operator_instruction_origin_for_action_stays_with_the_host,
    operator_instruction_context_for_action_requires_one_authorized_approval,
    operator_instruction_context_for_action_rechecks_uniqueness_after_open,
    operator_instruction_citation_requires_the_same_current_source,
    operator_instruction_citation_requires_an_unconditional_operative_ruling,
    operator_instruction_citation_separates_proposal_kinds_and_retries,
    operator_instruction_citation_keeps_the_recorded_principals_distinct,
    operator_instruction_citation_limits_the_commitment_to_one_proposal,
    operator_instruction_citation_rechecks_visibility_after_admission_read,
    operator_instruction_citation_never_substitutes_a_paraphrase,
    operator_instruction_citation_requires_principal_and_current_reader,
    a_consulted_voice_does_not_rule_a_replaced_ruling_stays_and_a_successor_reads_what_stands,
    ruling_by_id_keeps_the_original_decider_after_replacement,
    a_ruling_is_written_only_while_the_host_still_gives_the_grant,
    a_repeated_key_is_the_first_receipt_and_a_stale_version_is_refused,
    a_stored_proposal_that_is_no_machine_state_faults_every_input_on_it,
    a_responsible_party_the_host_binds_as_decider_rules_and_its_participants_do_not,
    a_replacement_covers_the_scope_and_the_work_of_the_ruling_it_replaces,
    only_the_seat_the_host_seats_now_opens_a_responsibility,
    a_successor_reads_the_version_it_takes_over_at_and_a_stranger_learns_nothing,
    a_take_over_and_a_ruling_of_the_earlier_seat_on_one_version_commit_exactly_once,
    a_readback_is_read_from_the_register_alone_and_the_participants_are_told,
    an_answer_that_changed_before_the_hold_writes_nothing,
    every_refusal_code_is_answered_by_some_input,
    the_same_key_text_of_another_caller_or_a_later_seat_is_another_key,
    work_released_before_the_commit_admits_nothing,
    the_register_reads_the_same_after_its_store_is_opened_again,
    a_ruling_of_another_responsibility_is_not_read_to_be_replaced,
    a_caller_with_no_part_reads_no_responsibility_it_names,
    a_read_in_seat_is_made_only_for_the_seat_the_host_seats_now,
    opening_requires_visible_held_work,
    a_register_checks_the_item_reader_only_inside_a_current_hold,
    a_recorded_register_key_answers_only_for_the_receipt_its_caller_can_read,
    a_later_hidden_delegation_does_not_hide_the_open_receipt,
    an_unrestricted_receipt_still_requires_its_named_records,
    a_losing_take_over_reads_only_the_version_its_held_succession_covers,
    a_losing_take_over_does_not_read_a_version_on_a_spent_generation,
    a_failed_optional_register_read_preserves_an_entitled_receipt,
    a_full_open_replay_rechecks_the_receipt_if_the_reader_loses_its_seat,
    a_full_register_read_rechecks_its_version_and_the_readers_seat,
    a_register_with_a_hidden_delegation_is_not_a_childless_register,
    a_service_kept_from_a_seat_the_member_left_reads_as_no_part,
    a_take_over_is_made_only_on_a_use_the_host_wrote_first,
    a_written_use_is_completed_once_and_a_spent_succession_gives_nothing,
);
