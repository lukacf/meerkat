//! Differential rows of the responsibility register: the SERVICE, driven
//! over the domains of the facts its inputs stand on, against a plain table
//! written out here.
//!
//! The register service decides nothing of a lifecycle itself: it states
//! facts to two generated machines (`WorkResponsibilityLifecycleMachine`,
//! `WorkRulingLifecycleMachine`) and carries out their answers. What it is
//! to answer is kept HERE, as ladders of plain conditions over the names of
//! a fixed world, and is compared with what the service does: each row
//! walks every combination of its dimensions, sets the fake host's tables
//! as the case says, makes the input through the service and requires the
//! table's answer and the table's list of questions to the host, in order.
//! A refused input must write nothing; after a committed one what it wrote
//! is read and, where it changed what a later case stands on, the world is
//! built again. The number of cases of each answer
//! is asserted, so a domain that shrinks or a step of a ladder that stops
//! being reached fails its row.
//!
//! Every row runs on the Memory stores and on the SQLite store.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::sync::Arc;

use crate::WorkGraphError;
use crate::order::{
    WorkActor, WorkCounterpartPartyRef, WorkExchangeId, WorkOrderDesignation, WorkOrderParty,
};
use crate::order_store_tests::namespace;
use crate::register::{
    WorkDecisionScope, WorkParticipantRole, WorkProposal, WorkProposalId, WorkRegisterError,
    WorkRegisterInput, WorkRegisterOutcome, WorkRegisterReceipt, WorkRegisterRole,
    WorkResponsibility, WorkResponsibilityId, WorkRuling, WorkRulingException, WorkRulingId,
    WorkRulingState, WorkVerdict,
};
use crate::register_rows::{
    Host, REALM, Rig, StoreKind, actor, chair_grant, committed, member, party, scope, to,
};
use crate::register_service::{WorkRegisterHostFacts, WorkRegisterService};
use crate::register_store::WorkRegisterStore;
use crate::types::{WorkItemId, WorkOwnerKey};

/// What the table says, and what the service did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Answer {
    /// The input committed.
    Committed,
    /// The input was refused with this wire code.
    Refused(&'static str),
    /// The input is invalid input: no input of the register.
    Invalid,
}

use Answer::{Committed, Invalid, Refused};

/// What the table tells of one case: the answer, and the questions the
/// host is asked for it, in order.
type Told = (Answer, &'static [&'static str]);

const NOTHING: &[&str] = &[];
const SEAT: &[&str] = &["seat"];
const GRANT: &[&str] = &["grant"];
const SEAT_THEN_GRANT: &[&str] = &["seat", "grant"];
const SUCCESSION: &[&str] = &["succession"];
const SUCCESSION_AND_USE: &[&str] = &["succession", "use"];

fn answer_of(result: Result<WorkRegisterOutcome, WorkRegisterError>) -> Answer {
    match result {
        Ok(WorkRegisterOutcome::Committed { .. }) => Committed,
        Err(WorkRegisterError::Refused(refused)) => Refused(refused.code()),
        Err(WorkRegisterError::Graph(WorkGraphError::InvalidInput(_))) => Invalid,
        other => panic!("neither a commit, a refusal nor invalid input: {other:?}"),
    }
}

/// What the service did with one input.
struct Made {
    answer: Answer,
    /// The questions the host was asked, in order.
    asked: Vec<&'static str>,
    receipt: Option<WorkRegisterReceipt>,
}

/// The cases of a row, counted by the answer the table tells.
#[derive(Default)]
struct Tally {
    cases: usize,
    counts: BTreeMap<Answer, usize>,
}

impl Tally {
    /// Require the service to have done what the table tells, and count
    /// the case.
    fn count(&mut self, told: Told, made: &Made, case: &dyn Debug) {
        assert_eq!((made.answer, made.asked.as_slice()), told, "{case:?}");
        self.cases += 1;
        *self.counts.entry(told.0).or_default() += 1;
    }

    fn counted(self) -> Vec<(Answer, usize)> {
        self.counts.into_iter().collect()
    }
}

/// Who makes an input on the plan's responsibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    /// The service is bound to nobody.
    Unbound,
    /// A member that takes no part.
    Outsider,
    /// The responsible party.
    Liaison,
    /// The consulted participant.
    Reviewer,
    /// The informed participant.
    Analyst,
    /// The decider the host bound.
    Chair,
}

const EVERYBODY: [Who; 6] = [
    Who::Unbound,
    Who::Outsider,
    Who::Liaison,
    Who::Reviewer,
    Who::Analyst,
    Who::Chair,
];

impl Who {
    fn actor(self) -> Option<WorkActor> {
        match self {
            Self::Unbound => None,
            Self::Outsider => Some(actor("outsider", 2)),
            Self::Liaison => Some(actor("liaison", 3)),
            Self::Reviewer => Some(actor("reviewer", 1)),
            Self::Analyst => Some(actor("analyst", 7)),
            Self::Chair => Some(actor("chair", 5)),
        }
    }

    /// The role a party that takes part is recorded with.
    const fn role(self) -> Option<WorkRegisterRole> {
        match self {
            Self::Unbound | Self::Outsider => None,
            Self::Liaison => Some(WorkRegisterRole::Responsible),
            Self::Reviewer => Some(WorkRegisterRole::Consulted),
            Self::Analyst => Some(WorkRegisterRole::Informed),
            Self::Chair => Some(WorkRegisterRole::Decider),
        }
    }

    /// The first steps of an input any party that takes part may make:
    /// `Some` where the caller takes none.
    const fn takes_no_part(self) -> Option<Answer> {
        match self {
            Self::Unbound => Some(Refused("actor_required")),
            Self::Outsider => Some(Refused("responsibility_not_found")),
            Self::Liaison | Self::Reviewer | Self::Analyst | Self::Chair => None,
        }
    }

    /// The first steps of an input only the responsible party makes:
    /// `Some` where the caller is not that party.
    const fn not_the_responsible_party(self) -> Option<Answer> {
        match self {
            Self::Reviewer | Self::Analyst | Self::Chair => Some(Refused("not_responsible")),
            other => other.takes_no_part(),
        }
    }
}

/// Whether the input names the version the responsibility stands at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    Current,
    Stale,
}

const VERSIONS: [Version; 2] = [Version::Current, Version::Stale];

/// What the host does when it is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostSays {
    /// It reads its tables and answers.
    Answers,
    /// No host answers are installed on the service.
    NotInstalled,
    /// It cannot read its tables now.
    Unreadable,
}

const HOSTS: [HostSays; 3] = [
    HostSays::Answers,
    HostSays::NotInstalled,
    HostSays::Unreadable,
];

/// What changes in the host's tables after its answers were taken and
/// before the commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    Nothing,
    /// Every member sits in another seat.
    SeatsChange,
    /// The host withdraws every grant.
    GrantsWithdrawn,
    /// The host withdraws every succession.
    SuccessionsWithdrawn,
}

impl Before {
    fn arm(self, host: &Host) {
        match self {
            Self::Nothing => {}
            Self::SeatsChange => host.before_hold(|host| {
                for (name, generation) in SEATS {
                    host.seat(name, generation + 100);
                }
            }),
            Self::GrantsWithdrawn => host.before_hold(Host::revoke_grants),
            Self::SuccessionsWithdrawn => host.before_hold(Host::withdraw_successions),
        }
    }
}

/// The seats the host gives while a case does not say otherwise.
const SEATS: [(&str, u64); 8] = [
    ("liaison", 3),
    ("worker", 4),
    ("reviewer", 1),
    ("analyst", 7),
    ("chair", 5),
    ("outsider", 2),
    ("helper", 6),
    ("newcomer", 8),
];

/// A piece of work of the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// The liaison's plan: responsibility A stands for it.
    Plan,
    /// A part of the plan the worker holds: delegated, responsibility B.
    Migration,
    /// A part of the plan the helper holds; no responsibility.
    Part,
    /// A part of the plan the principal `ops` holds; no responsibility.
    OpsPart,
    /// An item the outsider holds, no part of anything; no responsibility.
    Stray,
    /// An item the liaison holds, no part of anything; no responsibility.
    LiaisonFree,
    /// An item `ops` holds, for which its own responsibility stands.
    OpsOwned,
    /// An id that names no item.
    Missing,
}

impl Work {
    const fn key(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Migration => "migration",
            Self::Part => "part",
            Self::OpsPart => "ops_part",
            Self::Stray => "stray",
            Self::LiaisonFree => "liaison_free",
            Self::OpsOwned => "ops_owned",
            Self::Missing => "missing",
        }
    }

    /// The name of the owner that holds the item.
    const fn holder(self) -> Option<&'static str> {
        match self {
            Self::Plan | Self::LiaisonFree => Some("liaison"),
            Self::Migration => Some("worker"),
            Self::Part => Some("helper"),
            Self::OpsPart | Self::OpsOwned => Some("ops"),
            Self::Stray => Some("outsider"),
            Self::Missing => None,
        }
    }

    /// Whether a responsibility stands for it.
    const fn stands(self) -> bool {
        matches!(self, Self::Plan | Self::Migration | Self::OpsOwned)
    }

    /// Whether the graph records it as a part of the plan.
    const fn part_of_the_plan(self) -> bool {
        matches!(self, Self::Migration | Self::Part | Self::OpsPart)
    }
}

/// A party a request designates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    Helper,
    Worker,
    Reviewer,
    Chair,
    /// A member name the host seats nowhere.
    Ghost,
    /// The principal `ops`: an owner that is no mob member.
    Ops,
    /// The other side of an exchange: no owner of this graph.
    OtherSide,
}

impl Named {
    const fn name(self) -> &'static str {
        match self {
            Self::Helper => "helper",
            Self::Worker => "worker",
            Self::Reviewer => "reviewer",
            Self::Chair => "chair",
            Self::Ghost => "ghost",
            Self::Ops => "ops",
            Self::OtherSide => "research-liaison",
        }
    }

    fn designation(self) -> WorkOrderDesignation {
        match self {
            Self::Ops => WorkOrderDesignation::local(ops()),
            Self::OtherSide => WorkOrderDesignation::counterpart(
                WorkExchangeId::new("ops-to-research").unwrap(),
                WorkCounterpartPartyRef::new(self.name()).unwrap(),
            ),
            member => to(member.name()),
        }
    }

    const fn is_member(self) -> bool {
        !matches!(self, Self::Ops | Self::OtherSide)
    }

    /// The pin of a designated party: `Some` where it is not pinned. A
    /// party of another graph is no party of the register; an owner that
    /// is no mob member is the party it names; a mob member is pinned on
    /// the seat the host answers.
    fn not_pinned(self, host: HostSays) -> Option<Told> {
        if self == Self::OtherSide {
            return Some((Invalid, NOTHING));
        }
        if !self.is_member() {
            return None;
        }
        match host {
            HostSays::NotInstalled => Some((Refused("authority_not_live"), NOTHING)),
            HostSays::Unreadable => Some((Refused("authority_not_known"), SEAT)),
            HostSays::Answers if self == Self::Ghost => {
                Some((Refused("participant_not_seated"), SEAT))
            }
            HostSays::Answers => None,
        }
    }
}

fn ops() -> WorkOwnerKey {
    WorkOwnerKey::principal("ops").unwrap()
}

fn ops_party() -> WorkOrderParty {
    WorkOrderParty::local(ops()).unwrap()
}

fn other_side() -> WorkActor {
    WorkActor::counterpart(
        WorkExchangeId::new("ops-to-research").unwrap(),
        1,
        WorkCounterpartPartyRef::new("research-liaison").unwrap(),
    )
}

fn both_topics() -> WorkDecisionScope {
    scope(&["release.cut", "release.scope"])
}

/// The world every row is driven in.
struct World {
    rig: Rig,
    items: BTreeMap<&'static str, WorkItemId>,
    /// Responsibility A, for the plan.
    a: WorkResponsibilityId,
    /// A's version.
    version: u64,
    proposals: BTreeMap<&'static str, WorkProposalId>,
    rulings: BTreeMap<&'static str, WorkRulingId>,
}

impl World {
    async fn build(kind: StoreKind) -> Self {
        let rig = Rig::on(kind);
        let plan = rig.held_item(&member("liaison"), "release plan").await;
        let migration = rig.held_item(&member("worker"), "migration").await;
        let part = rig.held_item(&member("helper"), "a part").await;
        let ops_part = rig.held_item(&ops(), "ops part").await;
        let stray = rig.held_item(&member("outsider"), "stray").await;
        let liaison_free = rig.held_item(&member("liaison"), "liaison's own").await;
        let ops_owned = rig.held_item(&ops(), "ops' own").await;
        for child in [&migration, &part, &ops_part] {
            rig.part_of(child, &plan).await;
        }
        let mut world = Self {
            items: BTreeMap::from([
                ("plan", plan.id.clone()),
                ("migration", migration.id.clone()),
                ("part", part.id.clone()),
                ("ops_part", ops_part.id.clone()),
                ("stray", stray.id.clone()),
                ("liaison_free", liaison_free.id.clone()),
                ("ops_owned", ops_owned.id.clone()),
            ]),
            a: WorkResponsibilityId::generated(),
            version: 0,
            proposals: BTreeMap::new(),
            rulings: BTreeMap::new(),
            rig,
        };
        world.settle();
        // The principal's own responsibility.
        committed(
            world
                .service(
                    Some(WorkActor::host_principal(ops()).unwrap()),
                    HostSays::Answers,
                )
                .input(
                    world
                        .rig
                        .request(WorkRegisterInput::open(ops_owned.id.clone())),
                )
                .await,
        );
        // Responsibility A, with its parties.
        let opened = committed(
            world
                .rig
                .as_actor("liaison", 3)
                .input(world.rig.request(WorkRegisterInput::open(plan.id.clone())))
                .await,
        );
        world.a = opened.responsibility_id.clone();
        world.version = opened.responsibility_version;
        let child_work = migration.id.clone();
        let delegated = world
            .by_liaison(|a, version| {
                WorkRegisterInput::delegate(a, version, child_work, to("worker"))
            })
            .await;
        let b = delegated.child_id.unwrap();
        world
            .by_liaison(|a, version| {
                WorkRegisterInput::name(a, version, to("reviewer"), WorkParticipantRole::Consulted)
            })
            .await;
        world
            .by_liaison(|a, version| {
                WorkRegisterInput::name(a, version, to("analyst"), WorkParticipantRole::Informed)
            })
            .await;
        world
            .by_liaison(|a, version| {
                WorkRegisterInput::bind_decider(a, version, to("chair"), both_topics())
            })
            .await;
        // Responsibility B, the delegated child, with a proposal and a
        // ruling of its own: records of another responsibility.
        let worker = world.rig.as_actor("worker", 4);
        let chair = world.rig.as_actor("chair", 5);
        let b_bound = committed(
            worker
                .input(world.rig.request(WorkRegisterInput::bind_decider(
                    b.clone(),
                    1,
                    to("chair"),
                    scope(&["release.cut"]),
                )))
                .await,
        );
        let b_proposed = committed(
            worker
                .input(world.rig.request(WorkRegisterInput::propose(
                    b.clone(),
                    b_bound.responsibility_version,
                    scope(&["release.cut"]),
                    "Migrate on Friday?",
                )))
                .await,
        );
        let b_ruled = committed(
            chair
                .input(world.rig.request(WorkRegisterInput::rule(
                    b.clone(),
                    b_proposed.responsibility_version,
                    b_proposed.proposal_id.unwrap(),
                    WorkVerdict::Approved,
                    "Migrate on Friday.",
                )))
                .await,
        );
        let b_open = committed(
            worker
                .input(world.rig.request(WorkRegisterInput::propose(
                    b,
                    b_ruled.responsibility_version,
                    scope(&["release.cut"]),
                    "And on Monday?",
                )))
                .await,
        );
        world
            .proposals
            .insert("of_another", b_open.proposal_id.unwrap());
        world
            .rulings
            .insert("of_another", b_ruled.ruling_id.unwrap());
        // A's rulings: one replaced, one operative about the cut, one
        // operative about both topics; all three about the plan and the
        // migration.
        let both_work = vec![plan.id.clone(), migration.id.clone()];
        let first = world
            .ruled(scope(&["release.cut"]), both_work.clone(), None)
            .await;
        let second = world
            .ruled(
                scope(&["release.cut"]),
                both_work.clone(),
                Some(first.1.clone()),
            )
            .await;
        let wide = world.ruled(both_topics(), both_work.clone(), None).await;
        world.proposals.insert("replaced", first.0);
        world.rulings.insert("replaced", first.1);
        world.proposals.insert("ruled", second.0);
        world.rulings.insert("operative_cut", second.1);
        world.rulings.insert("operative_wide", wide.1);
        // A's open proposals.
        for (name, topics, work) in [
            ("open_cut_both", scope(&["release.cut"]), both_work.clone()),
            ("open_budget", scope(&["budget"]), both_work.clone()),
            (
                "open_cut_plan_only",
                scope(&["release.cut"]),
                vec![plan.id.clone()],
            ),
            ("open_wide", both_topics(), both_work.clone()),
        ] {
            let proposed = world
                .by_liaison(|a, version| {
                    WorkRegisterInput::propose(a, version, topics, name).affecting(work)
                })
                .await;
            world.proposals.insert(name, proposed.proposal_id.unwrap());
        }
        world
    }

    /// Put the host's tables as they are while a case does not say
    /// otherwise: every seat, the chair's grants for the plan (both
    /// topics) and for the migration (the cut), the grant of `ops` for the
    /// plan, and the two successions the host recorded for the plan (the
    /// newcomer and `ops` after the liaison).
    fn settle(&self) {
        let host = &self.rig.host;
        host.set_unreadable(false);
        host.clear_before_hold();
        for (name, generation) in SEATS {
            host.seat(name, generation);
        }
        host.revoke_grants();
        host.grant(party("chair", 5), self.item("plan"), both_topics());
        host.grant(
            party("chair", 5),
            self.item("migration"),
            scope(&["release.cut"]),
        );
        host.grant(ops_party(), self.item("plan"), both_topics());
        host.withdraw_successions();
        host.succeed(self.item("plan"), party("liaison", 3), party("newcomer", 8));
        host.succeed(self.item("plan"), party("liaison", 3), ops_party());
    }

    fn item(&self, name: &str) -> &WorkItemId {
        &self.items[name]
    }

    fn work(&self, work: Work) -> WorkItemId {
        match work {
            Work::Missing => WorkItemId::generated(),
            other => self.item(other.key()).clone(),
        }
    }

    async fn by_liaison(
        &mut self,
        input: impl FnOnce(WorkResponsibilityId, u64) -> WorkRegisterInput,
    ) -> WorkRegisterReceipt {
        let receipt = committed(
            self.rig
                .as_actor("liaison", 3)
                .input(self.rig.request(input(self.a.clone(), self.version)))
                .await,
        );
        self.version = receipt.responsibility_version;
        receipt
    }

    /// A proposal of the liaison's and the chair's ruling on it.
    async fn ruled(
        &mut self,
        topics: WorkDecisionScope,
        work: Vec<WorkItemId>,
        supersedes: Option<WorkRulingId>,
    ) -> (WorkProposalId, WorkRulingId) {
        let proposal = self
            .by_liaison(|a, version| {
                WorkRegisterInput::propose(a, version, topics, "A question.").affecting(work)
            })
            .await
            .proposal_id
            .unwrap();
        let mut rule = WorkRegisterInput::rule(
            self.a.clone(),
            self.version,
            proposal.clone(),
            WorkVerdict::Approved,
            "A ruling.",
        );
        if let Some(earlier) = supersedes {
            rule = rule.superseding(earlier);
        }
        let ruled = committed(
            self.rig
                .as_actor("chair", 5)
                .input(self.rig.request(rule))
                .await,
        );
        self.version = ruled.responsibility_version;
        (proposal, ruled.ruling_id.unwrap())
    }

    /// The service as `actor` has it, with or without host answers.
    fn service(&self, actor: Option<WorkActor>, host: HostSays) -> WorkRegisterService {
        let store: Arc<dyn WorkRegisterStore> = self.rig.register.clone();
        let mut service = WorkRegisterService::new(self.rig.graph(), store);
        if host != HostSays::NotInstalled {
            let facts: Arc<dyn WorkRegisterHostFacts> = self.rig.host.clone();
            service = service.with_host_facts(facts);
        }
        match actor {
            Some(actor) => service.bound_to(actor),
            None => service,
        }
    }

    fn version_named(&self, version: Version) -> u64 {
        match version {
            Version::Current => self.version,
            Version::Stale => self.version - 1,
        }
    }

    /// Make `input` as `actor` against a host that behaves as `host`,
    /// require that only a committed input wrote, and put the host's
    /// tables back.
    async fn make(
        &self,
        actor: Option<WorkActor>,
        host: HostSays,
        input: WorkRegisterInput,
    ) -> Made {
        self.rig.host.set_unreadable(host == HostSays::Unreadable);
        let steps = self.rig.steps().await;
        let asked_before = self.rig.host.questions().len();
        let result = self
            .service(actor, host)
            .input(self.rig.request(input.clone()))
            .await;
        let asked = self.rig.host.questions().split_off(asked_before);
        let receipt = match &result {
            Ok(WorkRegisterOutcome::Committed { receipt }) => Some(receipt.clone()),
            _ => None,
        };
        let answer = answer_of(result);
        let wrote = self.rig.steps().await - steps;
        assert_eq!(
            wrote,
            usize::from(answer == Committed),
            "{answer:?} wrote {wrote} steps: {input:?}"
        );
        self.settle();
        Made {
            answer,
            asked,
            receipt,
        }
    }

    async fn responsibility(&self, id: &WorkResponsibilityId) -> WorkResponsibility {
        self.rig
            .register
            .responsibility(REALM, &namespace(), id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn proposal(&self, id: &WorkProposalId) -> WorkProposal {
        self.rig
            .register
            .proposal(REALM, &namespace(), id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn ruling(&self, id: &WorkRulingId) -> WorkRuling {
        self.rig
            .register
            .ruling(REALM, &namespace(), id)
            .await
            .unwrap()
            .unwrap()
    }
}

// ---------------------------------------------------------------------
// A proposal.
// ---------------------------------------------------------------------

/// The work a proposal says it affects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Affects {
    /// None named: the responsibility's own work.
    OwnWork,
    Plan,
    /// The plan and the migration delegated under it.
    Both,
    /// A part of the plan that is not delegated: not under the
    /// responsibility.
    Part,
    Stray,
    PlanAndStray,
}

const AFFECTS: [Affects; 6] = [
    Affects::OwnWork,
    Affects::Plan,
    Affects::Both,
    Affects::Part,
    Affects::Stray,
    Affects::PlanAndStray,
];

impl Affects {
    const fn named(self) -> &'static [Work] {
        match self {
            Self::OwnWork => &[],
            Self::Plan => &[Work::Plan],
            Self::Both => &[Work::Plan, Work::Migration],
            Self::Part => &[Work::Part],
            Self::Stray => &[Work::Stray],
            Self::PlanAndStray => &[Work::Plan, Work::Stray],
        }
    }

    /// What the proposal is recorded as affecting.
    const fn recorded(self) -> &'static [Work] {
        match self {
            Self::OwnWork => &[Work::Plan],
            other => other.named(),
        }
    }

    /// Whether all of it is work under the plan's responsibility: the plan
    /// itself and the work delegated under it.
    const fn under(self) -> bool {
        matches!(self, Self::OwnWork | Self::Plan | Self::Both)
    }
}

#[derive(Debug, Clone, Copy)]
struct Proposing {
    who: Who,
    version: Version,
    affects: Affects,
}

/// The table: what a proposal is answered. The host is asked nothing, and
/// the answer is the same whatever the host is.
fn proposing_told(case: &Proposing) -> Told {
    if let Some(refused) = case.who.takes_no_part() {
        return (refused, NOTHING);
    }
    if case.version == Version::Stale {
        return (Refused("stale_register_version"), NOTHING);
    }
    if !case.affects.under() {
        return (Refused("work_not_under_responsibility"), NOTHING);
    }
    (Committed, NOTHING)
}

async fn the_service_and_the_table_decide_a_proposal_alike(kind: StoreKind) {
    let mut world = World::build(kind).await;
    let mut tally = Tally::default();
    for who in EVERYBODY {
        for version in VERSIONS {
            for affects in AFFECTS {
                for host in HOSTS {
                    let case = Proposing {
                        who,
                        version,
                        affects,
                    };
                    let case = (case, host);
                    let input = WorkRegisterInput::propose(
                        world.a.clone(),
                        world.version_named(version),
                        scope(&["release.cut"]),
                        "A question.",
                    )
                    .affecting(
                        affects
                            .named()
                            .iter()
                            .map(|work| world.work(*work))
                            .collect(),
                    );
                    let made = world.make(who.actor(), host, input).await;
                    tally.count(proposing_told(&case.0), &made, &case);
                    if let Some(receipt) = &made.receipt {
                        let proposal = world.proposal(receipt.proposal_id.as_ref().unwrap()).await;
                        assert_eq!(Some(proposal.proposer_role), who.role(), "{case:?}");
                        assert_eq!(
                            proposal.affects,
                            affects
                                .recorded()
                                .iter()
                                .map(|work| world.work(*work))
                                .collect::<Vec<_>>(),
                            "{case:?}"
                        );
                        // One more open proposal changes nothing a later
                        // case stands on but the version.
                        world.version = receipt.responsibility_version;
                    }
                }
            }
        }
    }
    assert_eq!(tally.cases, 6 * 2 * 6 * 3);
    assert_eq!(
        tally.counted(),
        vec![
            // Four parties that take part, three kinds of work under the
            // responsibility, three hosts.
            (Committed, 4 * 3 * 3),
            (Refused("actor_required"), 36),
            (Refused("responsibility_not_found"), 36),
            (Refused("stale_register_version"), 4 * 18),
            (Refused("work_not_under_responsibility"), 4 * 3 * 3),
        ]
    );
}

// ---------------------------------------------------------------------
// An answer, and a ruling.
// ---------------------------------------------------------------------

/// The proposal an answer or a ruling names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// An id that names no proposal.
    Nothing,
    /// An open proposal of another responsibility.
    OfAnother,
    /// Open, about the cut, affecting the plan and the migration.
    OpenCutBoth,
    /// Open, about the budget: outside the decider's bound scope.
    OpenBudget,
    /// Open, about the cut, affecting the plan only.
    OpenCutPlanOnly,
    /// Open, about the cut and the scope, affecting both.
    OpenWide,
    /// Ruled on; its ruling is operative.
    Ruled,
    /// Ruled on; its ruling was replaced.
    Replaced,
}

const ASKED: [Asked; 8] = [
    Asked::Nothing,
    Asked::OfAnother,
    Asked::OpenCutBoth,
    Asked::OpenBudget,
    Asked::OpenCutPlanOnly,
    Asked::OpenWide,
    Asked::Ruled,
    Asked::Replaced,
];

impl Asked {
    /// The topics and the affected work of an open proposal; `None` for a
    /// proposal that is not open on this responsibility.
    const fn open(self) -> Option<(&'static [&'static str], &'static [Work])> {
        const BOTH: &[Work] = &[Work::Plan, Work::Migration];
        match self {
            Self::OpenCutBoth => Some((&["release.cut"], BOTH)),
            Self::OpenBudget => Some((&["budget"], BOTH)),
            Self::OpenCutPlanOnly => Some((&["release.cut"], &[Work::Plan])),
            Self::OpenWide => Some((&["release.cut", "release.scope"], BOTH)),
            Self::Nothing | Self::OfAnother | Self::Ruled | Self::Replaced => None,
        }
    }

    /// The refusal of a proposal that is not open here.
    const fn not_open(self) -> Answer {
        match self {
            Self::Nothing | Self::OfAnother => Refused("proposal_not_found"),
            _ => Refused("proposal_not_open"),
        }
    }

    fn id(self, world: &World) -> WorkProposalId {
        match self {
            Self::Nothing => WorkProposalId::generated(),
            Self::OfAnother => world.proposals["of_another"].clone(),
            Self::OpenCutBoth => world.proposals["open_cut_both"].clone(),
            Self::OpenBudget => world.proposals["open_budget"].clone(),
            Self::OpenCutPlanOnly => world.proposals["open_cut_plan_only"].clone(),
            Self::OpenWide => world.proposals["open_wide"].clone(),
            Self::Ruled => world.proposals["ruled"].clone(),
            Self::Replaced => world.proposals["replaced"].clone(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Answering {
    who: Who,
    version: Version,
    asked: Asked,
}

/// The table: what an answer to a proposal is answered. The host is asked
/// nothing, and the answer is the same whatever the host is.
fn answering_told(case: &Answering) -> Told {
    if let Some(refused) = case.who.takes_no_part() {
        return (refused, NOTHING);
    }
    if case.version == Version::Stale {
        return (Refused("stale_register_version"), NOTHING);
    }
    if case.asked.open().is_none() {
        return (case.asked.not_open(), NOTHING);
    }
    (Committed, NOTHING)
}

async fn the_service_and_the_table_decide_an_answer_alike(kind: StoreKind) {
    let mut world = World::build(kind).await;
    let mut tally = Tally::default();
    for who in EVERYBODY {
        for version in VERSIONS {
            for asked in ASKED {
                for host in HOSTS {
                    let case = Answering {
                        who,
                        version,
                        asked,
                    };
                    let case = (case, host);
                    let input = WorkRegisterInput::answer(
                        world.a.clone(),
                        world.version_named(version),
                        asked.id(&world),
                        "An answer.",
                    );
                    let made = world.make(who.actor(), host, input).await;
                    tally.count(answering_told(&case.0), &made, &case);
                    if let Some(receipt) = &made.receipt {
                        let proposal = world.proposal(receipt.proposal_id.as_ref().unwrap()).await;
                        assert_eq!(
                            proposal.answers.last().map(|answer| answer.role),
                            who.role(),
                            "{case:?}"
                        );
                        // One more answer leaves the proposal open: it
                        // changes nothing a later case stands on but the
                        // version.
                        world.version = receipt.responsibility_version;
                    }
                }
            }
        }
    }
    assert_eq!(tally.cases, 6 * 2 * 8 * 3);
    assert_eq!(
        tally.counted(),
        vec![
            // Four parties that take part, four open proposals, three
            // hosts.
            (Committed, 4 * 4 * 3),
            (Refused("actor_required"), 48),
            (Refused("proposal_not_found"), 4 * 2 * 3),
            (Refused("proposal_not_open"), 4 * 2 * 3),
            (Refused("responsibility_not_found"), 48),
            (Refused("stale_register_version"), 4 * 24),
        ]
    );
}

/// What a ruling says it does not cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Except {
    Nothing,
    /// An exception about this piece of work.
    About(Work),
}

const EXCEPTIONS: [Except; 4] = [
    Except::Nothing,
    Except::About(Work::Plan),
    Except::About(Work::Migration),
    Except::About(Work::Stray),
];

/// The ruling a ruling names as the one it replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replaces {
    Nothing,
    /// Operative on this responsibility: about the cut, both pieces of
    /// work.
    OperativeCut,
    /// Operative on this responsibility: about the cut and the scope, both
    /// pieces of work.
    OperativeWide,
    /// A ruling of this responsibility that was replaced already.
    Replaced,
    /// An operative ruling of another responsibility.
    OfAnother,
    /// An id that names no ruling.
    Missing,
}

const REPLACES: [Replaces; 6] = [
    Replaces::Nothing,
    Replaces::OperativeCut,
    Replaces::OperativeWide,
    Replaces::Replaced,
    Replaces::OfAnother,
    Replaces::Missing,
];

impl Replaces {
    /// The topics of an operative ruling of this responsibility (each is
    /// about the plan and the migration); `None` for nothing to replace
    /// and for a ruling that is not operative here.
    const fn operative(self) -> Option<&'static [&'static str]> {
        match self {
            Self::OperativeCut => Some(&["release.cut"]),
            Self::OperativeWide => Some(&["release.cut", "release.scope"]),
            Self::Nothing | Self::Replaced | Self::OfAnother | Self::Missing => None,
        }
    }

    fn id(self, world: &World) -> Option<WorkRulingId> {
        match self {
            Self::Nothing => None,
            Self::OperativeCut => Some(world.rulings["operative_cut"].clone()),
            Self::OperativeWide => Some(world.rulings["operative_wide"].clone()),
            Self::Replaced => Some(world.rulings["replaced"].clone()),
            Self::OfAnother => Some(world.rulings["of_another"].clone()),
            Self::Missing => Some(WorkRulingId::generated()),
        }
    }
}

/// What the host says about the decider's grant when the ruling asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    Given,
    /// The host gives no such grant.
    NotGiven,
    /// Given at the question, withdrawn before the commit's hold.
    WithdrawnBeforeTheHold,
}

const GRANTS: [Grant; 3] = [Grant::Given, Grant::NotGiven, Grant::WithdrawnBeforeTheHold];

#[derive(Debug, Clone, Copy)]
struct Ruling {
    who: Who,
    version: Version,
    asked: Asked,
    except: Except,
    replaces: Replaces,
    host: HostSays,
    grant: Grant,
}

/// The table: what a ruling is answered. Who rules comes first; the host
/// is asked last, about the grant, and only by a ruling that everything
/// else admits.
fn ruling_told(case: &Ruling) -> Told {
    const BOUND_SCOPE: &[&str] = &["release.cut", "release.scope"];
    match case.who {
        Who::Liaison | Who::Reviewer | Who::Analyst => {
            return (Refused("not_the_decider"), NOTHING);
        }
        other => {
            if let Some(refused) = other.takes_no_part() {
                return (refused, NOTHING);
            }
        }
    }
    if case.version == Version::Stale {
        return (Refused("stale_register_version"), NOTHING);
    }
    let Some((topics, affects)) = case.asked.open() else {
        return (case.asked.not_open(), NOTHING);
    };
    if topics.iter().any(|topic| !BOUND_SCOPE.contains(topic)) {
        return (Refused("outside_decider_scope"), NOTHING);
    }
    if let Except::About(work) = case.except
        && !affects.contains(&work)
    {
        return (Refused("work_not_under_responsibility"), NOTHING);
    }
    if case.replaces != Replaces::Nothing {
        let Some(replaced_topics) = case.replaces.operative() else {
            return (Refused("ruling_not_operative"), NOTHING);
        };
        // Each operative ruling is about the plan and the migration.
        let covers = replaced_topics.iter().all(|topic| topics.contains(topic))
            && affects.contains(&Work::Plan)
            && affects.contains(&Work::Migration);
        if !covers {
            return (Refused("replacement_too_narrow"), NOTHING);
        }
    }
    match (case.host, case.grant) {
        (HostSays::NotInstalled, _) => (Refused("authority_not_live"), NOTHING),
        (HostSays::Unreadable, _) => (Refused("authority_not_known"), GRANT),
        (HostSays::Answers, Grant::NotGiven | Grant::WithdrawnBeforeTheHold) => {
            (Refused("authority_not_live"), GRANT)
        }
        (HostSays::Answers, Grant::Given) => (Committed, GRANT),
    }
}

/// Every ruling of the row. On the Memory stores that is every
/// combination. On the SQLite store, where every read of an input opens
/// its own connection, the decider's cases at the current version are
/// walked whole (every step of the ladder after the version), and the
/// cases that are answered before anything else is looked at (a caller
/// that is not the decider, an earlier version) are walked once for each
/// proposal named, with nothing else varied.
fn rulings(kind: StoreKind) -> Vec<Ruling> {
    let mut cases = Vec::new();
    for who in EVERYBODY {
        for version in VERSIONS {
            for asked in ASKED {
                for except in EXCEPTIONS {
                    for replaces in REPLACES {
                        for host in HOSTS {
                            for grant in GRANTS {
                                cases.push(Ruling {
                                    who,
                                    version,
                                    asked,
                                    except,
                                    replaces,
                                    host,
                                    grant,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    if kind == StoreKind::Sqlite {
        cases.retain(|case| {
            (case.who == Who::Chair && case.version == Version::Current)
                || (case.except == Except::Nothing
                    && case.replaces == Replaces::Nothing
                    && case.host == HostSays::Answers
                    && case.grant == Grant::Given)
        });
    }
    cases
}

async fn the_service_and_the_table_decide_a_ruling_alike(kind: StoreKind) {
    let mut world = World::build(kind).await;
    let mut tally = Tally::default();
    for case in rulings(kind) {
        let earlier = case.replaces.id(&world);
        let mut input = WorkRegisterInput::rule(
            world.a.clone(),
            world.version_named(case.version),
            case.asked.id(&world),
            WorkVerdict::Approved,
            "A ruling.",
        );
        if let Except::About(work) = case.except {
            input = input.with_exception(WorkRulingException::about(world.work(work), "Not this."));
        }
        if let Some(earlier) = earlier.clone() {
            input = input.superseding(earlier);
        }
        match case.grant {
            Grant::Given => {}
            Grant::NotGiven => world.rig.host.revoke_grants(),
            Grant::WithdrawnBeforeTheHold => world.rig.host.before_hold(Host::revoke_grants),
        }
        let made = world.make(case.who.actor(), case.host, input).await;
        tally.count(ruling_told(&case), &made, &case);
        if let Some(receipt) = &made.receipt {
            let ruling = world.ruling(receipt.ruling_id.as_ref().unwrap()).await;
            assert_eq!(ruling.decider.party, party("chair", 5), "{case:?}");
            assert_eq!(ruling.grant, chair_grant(), "{case:?}");
            assert_eq!(ruling.state, WorkRulingState::Operative, "{case:?}");
            assert_eq!(ruling.supersedes, earlier, "{case:?}");
            if let Some(earlier) = &earlier {
                let replaced = world.ruling(earlier).await;
                assert_eq!(
                    (replaced.state, replaced.superseded_by),
                    (WorkRulingState::Superseded, Some(ruling.id.clone())),
                    "{case:?}"
                );
            }
            world = World::build(kind).await;
        }
    }
    // The cases that are answered before the proposal is looked at, for
    // one caller and one version: all of them on the Memory stores (eight
    // proposals, each with four exceptions, six replaced rulings, three
    // hosts and three grants), one for each proposal on the SQLite store.
    let early = match kind {
        StoreKind::Memory => 1_728,
        StoreKind::Sqlite => 8,
    };
    assert_eq!(tally.cases, 1_728 + early + 5 * 2 * early);
    assert_eq!(
        tally.counted(),
        vec![
            (Committed, RULINGS_COMMITTED),
            (Refused("actor_required"), 2 * early),
            (Refused("authority_not_known"), RULINGS_NOT_KNOWN),
            (Refused("authority_not_live"), RULINGS_NOT_LIVE),
            (Refused("not_the_decider"), 3 * 2 * early),
            (Refused("outside_decider_scope"), 216),
            (Refused("proposal_not_found"), 2 * 216),
            (Refused("proposal_not_open"), 2 * 216),
            (Refused("replacement_too_narrow"), RULINGS_TOO_NARROW),
            (Refused("responsibility_not_found"), 2 * early),
            (Refused("ruling_not_operative"), RULINGS_NOT_OPERATIVE),
            (Refused("stale_register_version"), early),
            (
                Refused("work_not_under_responsibility"),
                RULINGS_EXCEPTION_ELSEWHERE
            ),
        ]
    );
}

// The chair's rulings on an open proposal within its scope, at the current
// version: three such proposals, each with four exceptions, six replaced
// rulings, three hosts and three grants (216 cases a proposal).
//
// An exception elsewhere: the stray for each (3 x 54), and the migration
// for the proposal about the plan only (54).
const RULINGS_EXCEPTION_ELSEWHERE: usize = 4 * 54;
// Exceptions within: 3 for the two proposals about both pieces of work, 2
// for the one about the plan only: 8 groups of 54 cases, 9 of each
// replaced ruling.
// A replaced ruling that is not operative here (replaced already, of
// another responsibility, missing): 3 of the 6.
const RULINGS_NOT_OPERATIVE: usize = 8 * 3 * 9;
// Too narrow: the cut on both does not cover the wide ruling (3 groups);
// the plan only covers neither operative ruling (2 groups x 2).
const RULINGS_TOO_NARROW: usize = (3 + 2 * 2) * 9;
// What is left reaches the host: nothing replaced in every group (8), the
// cut ruling under the cut on both (3) and under the wide proposal (3),
// the wide ruling under the wide proposal (3): 17 groups of 9 cases, by
// host and grant: not installed 3, unreadable 3, answers and not given or
// withdrawn 2, answers and given 1.
const RULINGS_NOT_KNOWN: usize = 17 * 3;
const RULINGS_NOT_LIVE: usize = 17 * (3 + 2);
const RULINGS_COMMITTED: usize = 17;

// ---------------------------------------------------------------------
// The opening of a responsibility.
// ---------------------------------------------------------------------

/// Who opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opener {
    Unbound,
    /// The liaison, bound in the seat the host seats it in.
    Liaison,
    /// The liaison's name, bound in a seat the host does not seat now.
    LaterLiaison,
    /// The principal `ops`.
    Ops,
    /// The other side of an exchange.
    OtherSide,
}

const OPENERS: [Opener; 5] = [
    Opener::Unbound,
    Opener::Liaison,
    Opener::LaterLiaison,
    Opener::Ops,
    Opener::OtherSide,
];

impl Opener {
    fn actor(self) -> Option<WorkActor> {
        match self {
            Self::Unbound => None,
            Self::Liaison => Some(actor("liaison", 3)),
            Self::LaterLiaison => Some(actor("liaison", 9)),
            Self::Ops => Some(WorkActor::host_principal(ops()).unwrap()),
            Self::OtherSide => Some(other_side()),
        }
    }
}

const OPENED: [Work; 6] = [
    Work::LiaisonFree,
    Work::Plan,
    Work::Stray,
    Work::OpsPart,
    Work::OpsOwned,
    Work::Missing,
];

#[derive(Debug, Clone, Copy)]
struct Opening {
    who: Opener,
    work: Work,
    host: HostSays,
    before: Before,
}

/// The table: what an open is answered. A mob member opens only as the
/// seat the host seats now, which the host is asked for first; an owner
/// that is no mob member is asked nothing about.
fn opening_told(case: &Opening) -> Told {
    let (name, asked) = match case.who {
        Opener::Unbound => return (Refused("actor_required"), NOTHING),
        Opener::OtherSide => return (Invalid, NOTHING),
        Opener::Ops => ("ops", NOTHING),
        Opener::Liaison | Opener::LaterLiaison => {
            match case.host {
                HostSays::NotInstalled => return (Refused("authority_not_live"), NOTHING),
                HostSays::Unreadable => return (Refused("authority_not_known"), SEAT),
                HostSays::Answers => {}
            }
            if case.who == Opener::LaterLiaison {
                return (Refused("authority_not_live"), SEAT);
            }
            ("liaison", SEAT)
        }
    };
    if case.work.holder() != Some(name) {
        return (Refused("work_not_held"), asked);
    }
    if case.work.stands() {
        return (Refused("responsibility_exists"), asked);
    }
    // The member's seat is held across the commit.
    if case.who == Opener::Liaison && case.before == Before::SeatsChange {
        return (Refused("authority_not_live"), asked);
    }
    (Committed, asked)
}

async fn the_service_and_the_table_decide_an_open_alike(kind: StoreKind) {
    let mut world = World::build(kind).await;
    let mut tally = Tally::default();
    for who in OPENERS {
        for work in OPENED {
            for host in HOSTS {
                for before in [Before::Nothing, Before::SeatsChange] {
                    let case = Opening {
                        who,
                        work,
                        host,
                        before,
                    };
                    before.arm(&world.rig.host);
                    let opened_work = world.work(work);
                    let made = world
                        .make(
                            who.actor(),
                            host,
                            WorkRegisterInput::open(opened_work.clone()),
                        )
                        .await;
                    tally.count(opening_told(&case), &made, &case);
                    if let Some(receipt) = &made.receipt {
                        let opened = world.responsibility(&receipt.responsibility_id).await;
                        assert_eq!(
                            Some(&opened.responsible),
                            who.actor().as_ref().map(WorkActor::party),
                            "{case:?}"
                        );
                        assert_eq!(
                            (opened.version, opened.parent, opened.work),
                            (1, None, opened_work),
                            "{case:?}"
                        );
                        world = World::build(kind).await;
                    }
                }
            }
        }
    }
    assert_eq!(tally.cases, 5 * 6 * 3 * 2);
    assert_eq!(
        tally.counted(),
        vec![
            // `ops` opens its free part against every host and whatever
            // changes (6); the liaison its free item while its seat stays (1).
            (Committed, 6 + 1),
            (Refused("actor_required"), 36),
            // An unreadable host, for the liaison in either seat.
            (Refused("authority_not_known"), 2 * 12),
            // No host for the liaison in either seat (2 x 12), the later seat
            // against a host that answers (12), the liaison's seat changed
            // before the hold (1).
            (Refused("authority_not_live"), 2 * 12 + 12 + 1),
            // `ops` for its own (6), the liaison for the plan (2).
            (Refused("responsibility_exists"), 6 + 2),
            // `ops` for the four it does not hold (4 x 6), the liaison in its
            // seat for the four it does not hold (4 x 2).
            (Refused("work_not_held"), 4 * 6 + 4 * 2),
            (Invalid, 36),
        ]
    );
}

// ---------------------------------------------------------------------
// A delegation.
// ---------------------------------------------------------------------

const DELEGATED: [Work; 4] = [Work::Part, Work::OpsPart, Work::Migration, Work::Stray];

const DELEGATES: [Named; 5] = [
    Named::Helper,
    Named::Worker,
    Named::Ops,
    Named::Ghost,
    Named::OtherSide,
];

#[derive(Debug, Clone, Copy)]
struct Delegation {
    who: Who,
    version: Version,
    child: Work,
    to: Named,
    host: HostSays,
    before: Before,
}

/// The table: what a delegation is answered.
fn delegation_told(case: &Delegation) -> Told {
    if let Some(refused) = case.who.not_the_responsible_party() {
        return (refused, NOTHING);
    }
    if case.version == Version::Stale {
        return (Refused("stale_register_version"), NOTHING);
    }
    if !case.child.part_of_the_plan() {
        return (Refused("not_a_child"), NOTHING);
    }
    if let Some(told) = case.to.not_pinned(case.host) {
        return told;
    }
    let asked = if case.to.is_member() { SEAT } else { NOTHING };
    if case.child.holder() != Some(case.to.name()) {
        return (Refused("work_not_held"), asked);
    }
    if case.child.stands() {
        return (Refused("responsibility_exists"), asked);
    }
    // A member's seat is held across the commit.
    if case.to.is_member() && case.before == Before::SeatsChange {
        return (Refused("authority_not_live"), asked);
    }
    (Committed, asked)
}

fn delegations() -> Vec<Delegation> {
    let mut cases = Vec::new();
    for who in EVERYBODY {
        for version in VERSIONS {
            for child in DELEGATED {
                for to in DELEGATES {
                    for host in HOSTS {
                        for before in [Before::Nothing, Before::SeatsChange] {
                            cases.push(Delegation {
                                who,
                                version,
                                child,
                                to,
                                host,
                                before,
                            });
                        }
                    }
                }
            }
        }
    }
    cases
}

async fn the_service_and_the_table_decide_a_delegation_alike(kind: StoreKind) {
    let mut world = World::build(kind).await;
    let mut tally = Tally::default();
    for case in delegations() {
        case.before.arm(&world.rig.host);
        let child_work = world.work(case.child);
        let input = WorkRegisterInput::delegate(
            world.a.clone(),
            world.version_named(case.version),
            child_work.clone(),
            case.to.designation(),
        );
        let made = world.make(case.who.actor(), case.host, input).await;
        tally.count(delegation_told(&case), &made, &case);
        if let Some(receipt) = &made.receipt {
            let child = world
                .responsibility(receipt.child_id.as_ref().unwrap())
                .await;
            assert_eq!(
                (
                    child.parent,
                    child.work,
                    child.responsible.designation(),
                    child.version
                ),
                (Some(world.a.clone()), child_work, case.to.designation(), 1),
                "{case:?}"
            );
            world = World::build(kind).await;
        }
    }
    assert_eq!(tally.cases, 6 * 2 * 4 * 5 * 3 * 2);
    // The liaison at the current version: four pieces of work, each with five
    // delegates, three hosts and two holds (30 cases a piece of work, 6 a
    // delegate).
    assert_eq!(
        tally.counted(),
        vec![
            // `ops` for its part against every host (6); the helper for
            // its part while its seat stays (1).
            (Committed, 6 + 1),
            (Refused("actor_required"), 240),
            // Three parts of the plan, three members, an unreadable host.
            (Refused("authority_not_known"), 3 * 3 * 2),
            // Three parts, three members, no host; the helper's seat
            // changed before the hold.
            (Refused("authority_not_live"), 3 * 3 * 2 + 1),
            (Refused("not_a_child"), 30),
            (Refused("not_responsible"), 3 * 240),
            // Three parts, the member the host seats nowhere.
            (Refused("participant_not_seated"), 3 * 2),
            // The worker for the migration, which is delegated already.
            (Refused("responsibility_exists"), 2),
            (Refused("responsibility_not_found"), 240),
            (Refused("stale_register_version"), 120),
            // `ops` for the two parts it does not hold (2 x 6); the helper
            // and the worker for the two each does not hold (2 x 2 each).
            (Refused("work_not_held"), 2 * 6 + 2 * 2 + 2 * 2),
            // Three parts, the other side of an exchange.
            (Invalid, 3 * 6),
        ]
    );
}

// ---------------------------------------------------------------------
// The naming of a participant.
// ---------------------------------------------------------------------

const PARTICIPANTS: [Named; 5] = [
    Named::Reviewer,
    Named::Helper,
    Named::Ops,
    Named::Ghost,
    Named::OtherSide,
];

const PARTICIPANT_ROLES: [WorkParticipantRole; 2] = [
    WorkParticipantRole::Consulted,
    WorkParticipantRole::Informed,
];

#[derive(Debug, Clone, Copy)]
struct Naming {
    who: Who,
    version: Version,
    named: Named,
    role: WorkParticipantRole,
    host: HostSays,
    before: Before,
}

/// The table: what the naming of a participant is answered. The reviewer
/// is named as consulted already.
fn naming_told(case: &Naming) -> Told {
    if let Some(refused) = case.who.not_the_responsible_party() {
        return (refused, NOTHING);
    }
    if case.version == Version::Stale {
        return (Refused("stale_register_version"), NOTHING);
    }
    if let Some(told) = case.named.not_pinned(case.host) {
        return told;
    }
    let asked = if case.named.is_member() {
        SEAT
    } else {
        NOTHING
    };
    if case.named == Named::Reviewer && case.role == WorkParticipantRole::Consulted {
        return (Refused("participant_exists"), asked);
    }
    // A member's seat is held across the commit.
    if case.named.is_member() && case.before == Before::SeatsChange {
        return (Refused("authority_not_live"), asked);
    }
    (Committed, asked)
}

fn namings() -> Vec<Naming> {
    let mut cases = Vec::new();
    for who in EVERYBODY {
        for version in VERSIONS {
            for named in PARTICIPANTS {
                for role in PARTICIPANT_ROLES {
                    for host in HOSTS {
                        for before in [Before::Nothing, Before::SeatsChange] {
                            cases.push(Naming {
                                who,
                                version,
                                named,
                                role,
                                host,
                                before,
                            });
                        }
                    }
                }
            }
        }
    }
    cases
}

async fn the_service_and_the_table_decide_the_naming_of_a_participant_alike(kind: StoreKind) {
    let mut world = World::build(kind).await;
    let mut tally = Tally::default();
    for case in namings() {
        case.before.arm(&world.rig.host);
        let input = WorkRegisterInput::name(
            world.a.clone(),
            world.version_named(case.version),
            case.named.designation(),
            case.role,
        );
        let made = world.make(case.who.actor(), case.host, input).await;
        tally.count(naming_told(&case), &made, &case);
        if made.receipt.is_some() {
            let stored = world.responsibility(&world.a).await;
            assert_eq!(
                stored
                    .participants
                    .last()
                    .map(|named| (named.party.designation(), named.role)),
                Some((case.named.designation(), case.role)),
                "{case:?}"
            );
            world = World::build(kind).await;
        }
    }
    assert_eq!(tally.cases, 6 * 2 * 5 * 2 * 3 * 2);
    // The liaison at the current version: five parties, each in two roles
    // with three hosts and two holds (12 cases a party).
    assert_eq!(
        tally.counted(),
        vec![
            // `ops` in both roles against every host (12); the reviewer as
            // informed (1) and the helper in both roles (2) while their
            // seats stay.
            (Committed, 12 + 1 + 2),
            (Refused("actor_required"), 120),
            // Three members, an unreadable host.
            (Refused("authority_not_known"), 3 * 4),
            // Three members, no host; the reviewer's (1) and the helper's
            // (2) seat changed before the hold.
            (Refused("authority_not_live"), 3 * 4 + 1 + 2),
            (Refused("not_responsible"), 3 * 120),
            // The reviewer as consulted, a second time.
            (Refused("participant_exists"), 2),
            (Refused("participant_not_seated"), 4),
            (Refused("responsibility_not_found"), 120),
            (Refused("stale_register_version"), 60),
            (Invalid, 12),
        ]
    );
}

// ---------------------------------------------------------------------
// The binding of a decider.
// ---------------------------------------------------------------------

const DECIDERS: [Named; 5] = [
    Named::Chair,
    Named::Reviewer,
    Named::Ops,
    Named::Ghost,
    Named::OtherSide,
];

/// The topic a decider is bound for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Topic {
    /// The host grants it to the chair and to `ops`.
    Cut,
    /// The host grants it to nobody.
    Budget,
}

#[derive(Debug, Clone, Copy)]
struct Binding {
    who: Who,
    version: Version,
    decider: Named,
    topic: Topic,
    host: HostSays,
    before: Before,
}

/// The table: what the binding of a decider is answered. The party is
/// pinned first; then the host is asked about its grant.
fn binding_told(case: &Binding) -> Told {
    if let Some(refused) = case.who.not_the_responsible_party() {
        return (refused, NOTHING);
    }
    if case.version == Version::Stale {
        return (Refused("stale_register_version"), NOTHING);
    }
    if let Some(told) = case.decider.not_pinned(case.host) {
        return told;
    }
    // A member is pinned only by a host that answers; what is left of the
    // other hosts is the owner that is no mob member.
    match case.host {
        HostSays::NotInstalled => return (Refused("authority_not_live"), NOTHING),
        HostSays::Unreadable => return (Refused("authority_not_known"), GRANT),
        HostSays::Answers => {}
    }
    let asked = if case.decider.is_member() {
        SEAT_THEN_GRANT
    } else {
        GRANT
    };
    let granted = matches!(case.decider, Named::Chair | Named::Ops) && case.topic == Topic::Cut;
    if !granted {
        return (Refused("authority_not_live"), asked);
    }
    // The grant, and a member's seat, are held across the commit.
    match case.before {
        Before::GrantsWithdrawn => (Refused("authority_not_live"), asked),
        Before::SeatsChange if case.decider.is_member() => (Refused("authority_not_live"), asked),
        _ => (Committed, asked),
    }
}

fn bindings() -> Vec<Binding> {
    let mut cases = Vec::new();
    for who in EVERYBODY {
        for version in VERSIONS {
            for decider in DECIDERS {
                for topic in [Topic::Cut, Topic::Budget] {
                    for host in HOSTS {
                        for before in [
                            Before::Nothing,
                            Before::SeatsChange,
                            Before::GrantsWithdrawn,
                        ] {
                            cases.push(Binding {
                                who,
                                version,
                                decider,
                                topic,
                                host,
                                before,
                            });
                        }
                    }
                }
            }
        }
    }
    cases
}

async fn the_service_and_the_table_decide_the_binding_of_a_decider_alike(kind: StoreKind) {
    let mut world = World::build(kind).await;
    let mut tally = Tally::default();
    for case in bindings() {
        case.before.arm(&world.rig.host);
        let topics = match case.topic {
            Topic::Cut => scope(&["release.cut"]),
            Topic::Budget => scope(&["budget"]),
        };
        let input = WorkRegisterInput::bind_decider(
            world.a.clone(),
            world.version_named(case.version),
            case.decider.designation(),
            topics.clone(),
        );
        let made = world.make(case.who.actor(), case.host, input).await;
        tally.count(binding_told(&case), &made, &case);
        if made.receipt.is_some() {
            let bound = world.responsibility(&world.a).await.decider.unwrap();
            assert_eq!(
                (bound.party.designation(), bound.scope, bound.grant),
                (case.decider.designation(), topics, chair_grant()),
                "{case:?}"
            );
            world = World::build(kind).await;
        }
    }
    assert_eq!(tally.cases, 6 * 2 * 5 * 2 * 3 * 3);
    // The liaison at the current version: five parties, each with two topics,
    // three hosts and three holds (18 cases a party, 6 a host).
    assert_eq!(
        tally.counted(),
        vec![
            // `ops` for the cut while its grant stays (2: nothing changes,
            // the seats change); the chair for the cut while nothing
            // changes (1).
            (Committed, 2 + 1),
            (Refused("actor_required"), 180),
            // An unreadable host: at the seat for three members, at the
            // grant for `ops`.
            (Refused("authority_not_known"), 3 * 6 + 6),
            // No host: three members and `ops` (4 x 6). A host that
            // answers: no grant for the reviewer (6), none for the budget
            // for the chair and for `ops` (2 x 3), the grant withdrawn
            // before the hold for both (2), the chair's seat changed (1).
            (Refused("authority_not_live"), 4 * 6 + 6 + 2 * 3 + 2 + 1),
            (Refused("not_responsible"), 3 * 180),
            (Refused("participant_not_seated"), 6),
            (Refused("responsibility_not_found"), 180),
            (Refused("stale_register_version"), 90),
            (Invalid, 18),
        ]
    );
}

// ---------------------------------------------------------------------
// A take-over.
// ---------------------------------------------------------------------

/// Who takes over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taker {
    Unbound,
    /// The responsible party itself.
    Liaison,
    /// A participant; the host recorded no succession for it.
    Reviewer,
    /// A member that takes no part; no succession either.
    Outsider,
    /// The member the host seated on the plan after the liaison.
    Newcomer,
    /// The principal the host recorded as succeeding the liaison.
    Ops,
    OtherSide,
}

const TAKERS: [Taker; 7] = [
    Taker::Unbound,
    Taker::Liaison,
    Taker::Reviewer,
    Taker::Outsider,
    Taker::Newcomer,
    Taker::Ops,
    Taker::OtherSide,
];

impl Taker {
    fn actor(self) -> Option<WorkActor> {
        match self {
            Self::Unbound => None,
            Self::Liaison => Some(actor("liaison", 3)),
            Self::Reviewer => Some(actor("reviewer", 1)),
            Self::Outsider => Some(actor("outsider", 2)),
            Self::Newcomer => Some(actor("newcomer", 8)),
            Self::Ops => Some(WorkActor::host_principal(ops()).unwrap()),
            Self::OtherSide => Some(other_side()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Taking {
    who: Taker,
    work: Work,
    version: Version,
    host: HostSays,
    before: Before,
}

/// The table: what a take-over is answered. Of the work named here a
/// responsibility stands for the plan only. The answer is the same
/// whether or not one stands, and the version is looked at only for the
/// party the host says succeeds.
fn taking_told(case: &Taking) -> Told {
    match case.who {
        Taker::Unbound => return (Refused("actor_required"), NOTHING),
        Taker::OtherSide => return (Invalid, NOTHING),
        _ => {}
    }
    if !case.work.stands() || case.who == Taker::Liaison {
        return (Refused("not_the_successor"), NOTHING);
    }
    match case.host {
        HostSays::NotInstalled => return (Refused("not_the_successor"), NOTHING),
        HostSays::Unreadable => return (Refused("authority_not_known"), SUCCESSION),
        HostSays::Answers => {}
    }
    if !matches!(case.who, Taker::Newcomer | Taker::Ops) {
        return (Refused("not_the_successor"), SUCCESSION);
    }
    if case.version == Version::Stale {
        return (Refused("stale_register_version"), SUCCESSION);
    }
    // The use of the succession is asked of the host once the party
    // succeeds at the version that stands, and before anything is taken
    // over. The used succession is held across the commit.
    if case.before == Before::SuccessionsWithdrawn {
        return (Refused("authority_not_live"), SUCCESSION_AND_USE);
    }
    (Committed, SUCCESSION_AND_USE)
}

fn takings() -> Vec<Taking> {
    let mut cases = Vec::new();
    for who in TAKERS {
        for work in [Work::Plan, Work::LiaisonFree, Work::Missing] {
            for version in VERSIONS {
                for host in HOSTS {
                    for before in [Before::Nothing, Before::SuccessionsWithdrawn] {
                        cases.push(Taking {
                            who,
                            work,
                            version,
                            host,
                            before,
                        });
                    }
                }
            }
        }
    }
    cases
}

async fn the_service_and_the_table_decide_a_take_over_alike(kind: StoreKind) {
    let mut world = World::build(kind).await;
    let mut tally = Tally::default();
    for case in takings() {
        case.before.arm(&world.rig.host);
        let input =
            WorkRegisterInput::take_over(world.work(case.work), world.version_named(case.version));
        let made = world.make(case.who.actor(), case.host, input).await;
        tally.count(taking_told(&case), &made, &case);
        if made.receipt.is_some() {
            let taken = world.responsibility(&world.a).await;
            assert_eq!(
                Some(&taken.responsible),
                case.who.actor().as_ref().map(WorkActor::party),
                "{case:?}"
            );
            assert_eq!(
                taken
                    .predecessors
                    .iter()
                    .map(|tenure| tenure.party.clone())
                    .collect::<Vec<_>>(),
                vec![party("liaison", 3)],
                "{case:?}"
            );
            world = World::build(kind).await;
        }
    }
    assert_eq!(tally.cases, 7 * 3 * 2 * 3 * 2);
    // Five bound owners of this graph, 36 cases each: 24 for the two
    // pieces of work no responsibility stands for, 12 for the plan (4 a
    // host).
    assert_eq!(
        tally.counted(),
        vec![
            // The newcomer and `ops`, at the current version, while the
            // succession stays.
            (Committed, 2),
            (Refused("actor_required"), 36),
            // An unreadable host, for the four that are not the liaison.
            (Refused("authority_not_known"), 4 * 4),
            // The succession withdrawn before the hold.
            (Refused("authority_not_live"), 2),
            // No responsibility stands (5 x 24); the liaison itself (12); no
            // host for the four others (4 x 4); the host's "no" for the
            // reviewer and the outsider (2 x 4).
            (Refused("not_the_successor"), 5 * 24 + 12 + 4 * 4 + 2 * 4),
            // The newcomer and `ops` at an earlier version.
            (Refused("stale_register_version"), 2 * 2),
            (Invalid, 36),
        ]
    );
}

/// Run every listed row on the Memory stores and on the SQLite store: one
/// test per row and store, named `on_memory::<row>` and `on_sqlite::<row>`.
/// A row that is not listed here runs on neither, so a new row is added to
/// the list below.
macro_rules! register_table_rows {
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

register_table_rows!(
    the_service_and_the_table_decide_a_proposal_alike,
    the_service_and_the_table_decide_an_answer_alike,
    the_service_and_the_table_decide_a_ruling_alike,
    the_service_and_the_table_decide_an_open_alike,
    the_service_and_the_table_decide_a_delegation_alike,
    the_service_and_the_table_decide_the_naming_of_a_participant_alike,
    the_service_and_the_table_decide_the_binding_of_a_decider_alike,
    the_service_and_the_table_decide_a_take_over_alike,
);
