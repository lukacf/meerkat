//! Canonical lifecycle authority for ONE responsibility of the
//! responsibility register.
//!
//! A responsibility says who answers for one piece of work. It is opened
//! by the party that holds the work, or created as the delegated child of
//! another responsibility; its responsible party names consulted and
//! informed participants, records the decider the host bound, and
//! delegates child work; a member the host seated on it later takes it
//! over. This machine owns which of those happens, by whom, at which
//! version, and on which facts: the record's phase (absent, held), its
//! version, whether a decider is bound and whether it was delegated.
//!
//! # Scope discipline
//!
//! Record-scoped: one machine state per responsibility, rebuilt from the
//! stored record. Host-free and store-free: every input carries what the
//! shell read as raw facts, and the guards decide. The machine does NOT
//! own:
//!
//! - **Storage.** Whether a key is a replay or a conflict, the lookup of
//!   the record, a race lost inside a commit. For a delegation, a naming
//!   and the recording of a decider the shell gives a caller with no part
//!   nothing of the record it names and asks the machine at `Absent`: its
//!   state is rebuilt only for a party that takes part, so a stored record
//!   that is no state of this machine is a fault to such a party alone.
//!   The record that stands for a delegated child's work is read only
//!   where the caller is the responsible party.
//! - **Identity.** It holds no party and no work. The shell compares the
//!   bound actor with the responsible party and the other parties and
//!   reports the relation, and reports the kind of a party a request
//!   designates.
//! - **The work item's own rules.** Whether a party holds an item and
//!   whether one item is a part of another are facts of the WorkGraph's
//!   own machines, read by the shell and stated here.
//! - **Proposals and rulings.** Their lifecycle is
//!   `WorkRulingLifecycleMachine`'s; a committed step of one is reported
//!   here only because it takes the responsibility's next version.
//!
//! # What it decides
//!
//! - A responsibility is opened only by a bound owner of this graph that
//!   holds the work, and only where none stands for that work. A mob
//!   member opens only as the seat the host seats now: a seat of the same
//!   member name that the host does not seat opens nothing.
//! - Delegating, naming a participant and recording the decider are the
//!   responsible party's alone, at the version it read. A participant is
//!   refused `not_responsible`; a party that takes no part is answered as
//!   if there were no responsibility.
//! - A named party is pinned before it is recorded: an owner that is no
//!   mob member as it is named, a mob member on the seat the host answers.
//!   A party of another graph is no party of the register.
//! - A delegated child is recorded only for work that is a part of the
//!   responsibility's work, held by the party it was delegated to, with
//!   no responsibility standing for it; the parent keeps everything but
//!   its version.
//! - A decider is recorded only on the host's answer that the party holds
//!   a decision grant for the scope.
//! - A take-over is admitted only on the host's answer that it seated the
//!   bound party on this responsibility; the responsible party itself
//!   does not take over, the version is looked at only then, and where no
//!   responsibility stands the answer is the one a party that does not
//!   succeed gets.
//!
//! # Staging discipline
//!
//! The host is asked last and only where the machine asks: for the bound
//! actor's own seat at an open (`ActorSeat`), for the seat
//! of a named member (`PartySeat`), then for a decision grant
//! (`DecisionGrant`), or for a succession (`Succession`). A fact about a
//! pinned party (whether it holds the delegated work, whether it is named
//! already) means nothing before the party is pinned and is read by no
//! guard until then.
//!
//! # Totality discipline
//!
//! Every (phase, input) pair has an explicit arm, a refusal arm stays in
//! the phase it matched and changes nothing, and there is no catch-all
//! arm.
//!
//! The arms for an unbound caller are part of that totality and are not
//! reached from the register service: a key is its caller's, so the
//! service has to know the caller before it can look a key up, and it
//! answers an unbound caller `actor_required` itself, before the request's
//! shape, the key and the machine. The arms state the same answer for a
//! shell that asks the machine first; they are no second rule.

use meerkat_machine_dsl::machine;

/// How the bound actor of an input relates to the responsibility. The
/// shell compares parties whole, a pinned seat included, and reports the
/// result; it decides nothing with it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilityActorRelation {
    /// The service is bound to no actor.
    #[default]
    Unbound,
    /// The bound actor is the responsible party.
    Responsible,
    /// The bound actor takes part without being responsible: the bound
    /// decider, a consulted or an informed participant.
    Participant,
    /// The bound actor takes no part in the responsibility.
    Neither,
}

/// What kind of party a request designates.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilityPartyKind {
    /// An owner of this graph that is no mob member: it has no seat and
    /// is pinned as it is named.
    #[default]
    Principal,
    /// A mob member of this graph: it is pinned to the seat the host
    /// answers.
    Member,
    /// The other side of an exchange: no party of the register.
    Counterpart,
}

/// What the host answers about the seat of a named mob member.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilitySeatAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// The member sits in a seat now: it is pinned to it.
    Seated,
    /// The host seats no such member now.
    NotSeated,
    /// The host could not read its roster now.
    NotKnown,
}

/// What the host answers about the bound actor's own seat, against the
/// seat the actor is bound in.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilityStandingAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// The host seats the member in exactly that seat now.
    Current,
    /// The host seats the member in another seat now, or in none.
    NotCurrent,
    /// The host could not read its roster now.
    NotKnown,
}

/// What the host answers about a named party's grant to decide the
/// scope for the responsibility's work.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilityGrantAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// The party holds a grant that covers it.
    Granted,
    /// The host read its grants, and none does.
    NotGranted,
    /// The host could not read what the answer stands on.
    NotKnown,
}

/// What the host answers about whether it seated the bound party on
/// the responsibility the responsible party held.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilitySuccessionAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// The host seated it on this responsibility.
    Succeeds,
    /// The host read its record, and it did not.
    DoesNotSucceed,
    /// The host could not read what the answer stands on.
    NotKnown,
    /// The host seated it on this responsibility by a row that a
    /// take-over has used: the use is written in the host's record.
    Used,
}

/// What the host answered when the take-over asked the use of the
/// succession it stands on: the write of the host's record that marks the
/// succession as used. The use comes before the take-over.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilitySuccessionUse {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// The use is written in the host's record.
    Written,
    /// The host's record refused the use: it holds no such row, the row
    /// was used already, or its release is owed.
    Refused,
    /// The host serves no use of a succession.
    NotServed,
    /// The host cannot say that the use is written, and did not refuse
    /// it: its record's write is under way, ended with no known outcome
    /// or did not write, or its record could not be read.
    NotKnown,
}

/// Why an input was refused. Each member is one wire code of the
/// register service, by name; the machine adds none.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilityLifecycleRefusal {
    /// `actor_required`
    #[default]
    ActorRequired,
    /// `responsibility_not_found`
    ResponsibilityNotFound,
    /// `responsibility_exists`
    ResponsibilityExists,
    /// `work_not_held`
    WorkNotHeld,
    /// `not_a_child`
    NotAChild,
    /// `not_responsible`
    NotResponsible,
    /// `participant_not_seated`
    ParticipantNotSeated,
    /// `participant_exists`
    ParticipantExists,
    /// `stale_register_version`
    StaleRegisterVersion,
    /// `not_the_successor`
    NotTheSuccessor,
    /// `authority_not_live`
    AuthorityNotLive,
    /// `authority_not_known`
    AuthorityNotKnown,
}

/// Why an input is no input of a responsibility's lifecycle at all:
/// what the register service answers as invalid input or a fault of its
/// own, not as a refusal code.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilityLifecycleInvalid {
    /// A party of the register is an owner of this graph: the request
    /// designates the other side of an exchange.
    #[default]
    PartyOfAnotherGraph,
    /// A step of a proposal was reported for a responsibility that does
    /// not stand.
    NoResponsibilityToAdvance,
}

/// What the shell must read next before the machine can decide.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkResponsibilityFactsNeeded {
    /// The host's answer about the seat of the named mob member, and
    /// with it the facts about the party that seat pins.
    #[default]
    PartySeat,
    /// The host's answer about the pinned party's grant for the scope
    /// and the responsibility's work.
    DecisionGrant,
    /// The host's answer about whether it seated the bound party on
    /// this responsibility.
    Succession,
    /// The host's answer to the use of the succession the take-over
    /// stands on: asked once the host answered that the party succeeds,
    /// and only for the version the responsibility stands at.
    SuccessionUse,
    /// The host's answer about the bound actor's own seat.
    ActorSeat,
}

machine! {
    machine WorkResponsibilityLifecycleMachine {
        version: 1,
        rust: "self" / "catalog::dsl::work_responsibility_lifecycle",

        state {
            lifecycle_phase: WorkResponsibilityLifecyclePhase,
            // The record's version: 0 while Absent, 1 when it is opened, one
            // more at every committed input on it and on its proposals. An
            // input of a party states the version it read.
            version: u64,
            // Whether a decider is recorded. Set by the first binding.
            decider_bound: bool,
            // Whether it was created as the child of a delegation. Set at
            // its creation; never moves.
            delegated: bool,
        }

        init(Absent) {
            version = 0,
            decider_bound = false,
            delegated = false,
        }

        terminal []

        phase WorkResponsibilityLifecyclePhase {
            // No responsibility stands under this id.
            Absent,
            // A party answers for the work.
            Held,
        }

        input WorkResponsibilityLifecycleInput {
            // The bound actor opens the responsibility for a piece of work.
            // `actor_kind` is the kind of the bound actor, `standing` the
            // host's answer about its own seat (asked only of a member), and
            // `holds_work` says whether it holds that work.
            Open {
                bound: bool,
                actor_kind: Enum<WorkResponsibilityPartyKind>,
                host_answers_installed: bool,
                standing: Enum<WorkResponsibilityStandingAnswer>,
                holds_work: bool
            },
            // The record is created as the child of a delegation. No
            // party's act of its own: the commit of the delegation makes it.
            OpenDelegated,
            // The responsible party records a delegation. `is_child` says
            // whether the delegated work is a part of this work;
            // `delegate_holds` whether the pinned party holds it;
            // `child_free` whether the child's own record answered that it
            // can be created (the last two mean nothing before the party is
            // pinned).
            Delegate {
                actor: Enum<WorkResponsibilityActorRelation>,
                expected_version: u64,
                is_child: bool,
                party_kind: Enum<WorkResponsibilityPartyKind>,
                host_answers_installed: bool,
                seat: Enum<WorkResponsibilitySeatAnswer>,
                delegate_holds: bool,
                child_free: bool
            },
            // The responsible party names a consulted or an informed
            // participant. `already_named` says whether the pinned party is
            // named in that role already.
            Name {
                actor: Enum<WorkResponsibilityActorRelation>,
                expected_version: u64,
                party_kind: Enum<WorkResponsibilityPartyKind>,
                host_answers_installed: bool,
                seat: Enum<WorkResponsibilitySeatAnswer>,
                already_named: bool
            },
            // The responsible party records the decider the host bound.
            BindDecider {
                actor: Enum<WorkResponsibilityActorRelation>,
                expected_version: u64,
                party_kind: Enum<WorkResponsibilityPartyKind>,
                host_answers_installed: bool,
                seat: Enum<WorkResponsibilitySeatAnswer>,
                grant: Enum<WorkResponsibilityGrantAnswer>
            },
            // The bound actor takes the responsibility over as the member
            // the host seated on it.
            // `succession_use` is what the host answered to the use of
            // the succession; `generation_taken` whether the register's
            // own record holds a take-over made on the generation the
            // host's answer carried (read only with such an answer).
            TakeOver {
                actor: Enum<WorkResponsibilityActorRelation>,
                actor_kind: Enum<WorkResponsibilityPartyKind>,
                expected_version: u64,
                host_answers_installed: bool,
                succession: Enum<WorkResponsibilitySuccessionAnswer>,
                succession_use: Enum<WorkResponsibilitySuccessionUse>,
                generation_taken: bool
            },
            // A step of a proposal on this responsibility committed. No
            // party's act of its own.
            RecordProposalStep,
        }

        effect WorkResponsibilityLifecycleEffect {
            // The record moved and stands at this version.
            ResponsibilityMoved { version: u64 },
            // The move delegates: the child's own record is created in the
            // same commit.
            DelegatedChildOpened,
            // The move names a participant.
            ParticipantNamed,
            // The move records the decider.
            DeciderBound,
            // The move is a take-over: the bound actor is the responsible
            // party now and the earlier one its predecessor.
            ResponsibilityTakenOver,
            // The input is refused with this code.
            InputRefused { reason: Enum<WorkResponsibilityLifecycleRefusal> },
            // The input is no input of a responsibility's lifecycle.
            InputInvalid { reason: Enum<WorkResponsibilityLifecycleInvalid> },
            // Nothing is decided yet: read this, and ask again.
            FactsRequired { facts: Enum<WorkResponsibilityFactsNeeded> },
        }

        // A designated party is pinned: an owner that is no mob member as
        // it is named, a mob member on the seat a host answered.
        helper party_pinned(
            party_kind: WorkResponsibilityPartyKind,
            host_answers_installed: bool,
            seat: WorkResponsibilitySeatAnswer
        ) -> bool {
            party_kind == WorkResponsibilityPartyKind::Principal
                || (
                    party_kind == WorkResponsibilityPartyKind::Member
                    && host_answers_installed
                    && seat == WorkResponsibilitySeatAnswer::Seated
                )
        }

        // The bound actor's own seat stands: an owner that is no mob member
        // has none to lose, a mob member is in the seat the host seats now.
        helper own_seat_stands(
            actor_kind: WorkResponsibilityPartyKind,
            host_answers_installed: bool,
            standing: WorkResponsibilityStandingAnswer
        ) -> bool {
            actor_kind == WorkResponsibilityPartyKind::Principal
                || (
                    actor_kind == WorkResponsibilityPartyKind::Member
                    && host_answers_installed
                    && standing == WorkResponsibilityStandingAnswer::Current
                )
        }

        // No responsibility: no version, no decider, no parent.
        invariant absent_holds_nothing {
            self.lifecycle_phase != Phase::Absent
                || (
                    self.version == 0
                    && self.decider_bound == false
                    && self.delegated == false
                )
        }

        // A responsibility that stands was opened: it has a version.
        invariant held_has_a_version {
            self.lifecycle_phase != Phase::Held || self.version != 0
        }

        // The moves and what they carry: the service persists them in one
        // commit.
        disposition ResponsibilityMoved => local seam OwnerRealizationOnly,
        disposition DelegatedChildOpened => local seam OwnerRealizationOnly,
        disposition ParticipantNamed => local seam OwnerRealizationOnly,
        disposition DeciderBound => local seam OwnerRealizationOnly,
        disposition ResponsibilityTakenOver => local seam OwnerRealizationOnly,
        // Verdicts: the service mirrors them as its typed answer.
        disposition InputRefused => local seam SurfaceResultAlignment,
        disposition InputInvalid => local seam SurfaceResultAlignment,
        disposition FactsRequired => local seam SurfaceResultAlignment,

        // ------------------------------------------------------------------
        // Open
        // The bound actor, that it is an owner of this graph, its own seat as the
        // host seats it now, that it holds the work, then that no responsibility
        // stands for it. A member opens only as the seat the host seats now: a
        // seat of the same name that the host does not seat opens nothing.
        // ------------------------------------------------------------------

        transition OpenUnbound {
            per_phase [Absent, Held]
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "unbound" { bound == false }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ActorRequired }
        }

        transition OpenByAnotherGraph {
            per_phase [Absent, Held]
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "bound" { bound }
            guard "another_graph" { actor_kind == WorkResponsibilityPartyKind::Counterpart }
            update {}
            to Absent
            emit InputInvalid { reason: WorkResponsibilityLifecycleInvalid::PartyOfAnotherGraph }
        }

        transition OpenMemberNoHost {
            per_phase [Absent, Held]
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "bound" { bound }
            guard "a_member" { actor_kind == WorkResponsibilityPartyKind::Member }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotLive }
        }

        transition OpenNeedsOwnSeat {
            per_phase [Absent, Held]
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "bound" { bound }
            guard "a_member" { actor_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "seat_not_asked" { standing == WorkResponsibilityStandingAnswer::NotAsked }
            update {}
            to Absent
            emit FactsRequired { facts: WorkResponsibilityFactsNeeded::ActorSeat }
        }

        transition OpenNotTheSeatedSeat {
            per_phase [Absent, Held]
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "bound" { bound }
            guard "a_member" { actor_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "another_seat_or_none" { standing == WorkResponsibilityStandingAnswer::NotCurrent }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotLive }
        }

        transition OpenOwnSeatNotKnown {
            per_phase [Absent, Held]
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "bound" { bound }
            guard "a_member" { actor_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "seat_not_known" { standing == WorkResponsibilityStandingAnswer::NotKnown }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotKnown }
        }

        transition OpenWorkNotHeld {
            per_phase [Absent, Held]
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "bound" { bound }
            guard "own_seat_stands" { own_seat_stands(actor_kind, host_answers_installed, standing) }
            guard "work_not_held" { holds_work == false }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::WorkNotHeld }
        }

        transition OpenOnExisting {
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "bound" { bound }
            guard "own_seat_stands" { own_seat_stands(actor_kind, host_answers_installed, standing) }
            guard "work_held" { holds_work }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityExists }
        }

        transition Open {
            on input Open { bound, actor_kind, host_answers_installed, standing, holds_work }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { bound }
            guard "own_seat_stands" { own_seat_stands(actor_kind, host_answers_installed, standing) }
            guard "work_held" { holds_work }
            update {
                self.version = 1;
            }
            to Held
            emit ResponsibilityMoved { version: self.version }
        }

        // ------------------------------------------------------------------
        // OpenDelegated
        // The child of a delegation: made by the commit of the delegation, and
        // only where no responsibility stands for the child's work.
        // ------------------------------------------------------------------

        transition OpenDelegatedOnExisting {
            on input OpenDelegated {}
            guard "held" { self.lifecycle_phase == Phase::Held }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityExists }
        }

        transition OpenDelegated {
            on input OpenDelegated {}
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            update {
                self.version = 1;
                self.delegated = true;
            }
            to Held
            emit ResponsibilityMoved { version: self.version }
        }

        // ------------------------------------------------------------------
        // Delegate
        // The party, the version, that the work is a part of this work, the
        // party it is delegated to, that this party holds it, then that no
        // responsibility stands for it.
        // ------------------------------------------------------------------

        transition DelegateUnbound {
            per_phase [Absent, Held]
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "unbound" { actor == WorkResponsibilityActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ActorRequired }
        }

        transition DelegateNoPart {
            per_phase [Absent, Held]
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "no_part" { actor == WorkResponsibilityActorRelation::Neither }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityNotFound }
        }

        transition DelegateNoResponsibility {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "a_party" { actor == WorkResponsibilityActorRelation::Responsible || actor == WorkResponsibilityActorRelation::Participant }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityNotFound }
        }

        transition DelegateNotResponsible {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "participant" { actor == WorkResponsibilityActorRelation::Participant }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotResponsible }
        }

        transition DelegateStale {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "another_version" { expected_version != self.version }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::StaleRegisterVersion }
        }

        transition DelegateNotAChild {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "not_a_part" { is_child == false }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotAChild }
        }

        transition DelegatePartyOfAnotherGraph {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_part" { is_child }
            guard "another_graph" { party_kind == WorkResponsibilityPartyKind::Counterpart }
            update {}
            to Held
            emit InputInvalid { reason: WorkResponsibilityLifecycleInvalid::PartyOfAnotherGraph }
        }

        transition DelegateMemberNoHost {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_part" { is_child }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotLive }
        }

        transition DelegateNeedsSeat {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_part" { is_child }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "seat_not_asked" { seat == WorkResponsibilitySeatAnswer::NotAsked }
            update {}
            to Held
            emit FactsRequired { facts: WorkResponsibilityFactsNeeded::PartySeat }
        }

        transition DelegateMemberNotSeated {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_part" { is_child }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "not_seated" { seat == WorkResponsibilitySeatAnswer::NotSeated }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ParticipantNotSeated }
        }

        transition DelegateSeatNotKnown {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_part" { is_child }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "seat_not_known" { seat == WorkResponsibilitySeatAnswer::NotKnown }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotKnown }
        }

        transition DelegateWorkNotHeld {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_part" { is_child }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "delegate_holds_not" { delegate_holds == false }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::WorkNotHeld }
        }

        transition DelegateChildTaken {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_part" { is_child }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "delegate_holds" { delegate_holds }
            guard "child_taken" { child_free == false }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityExists }
        }

        transition Delegate {
            on input Delegate { actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_part" { is_child }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "delegate_holds" { delegate_holds }
            guard "child_free" { child_free }
            update {
                self.version += 1;
            }
            to Held
            emit ResponsibilityMoved { version: self.version }
            emit DelegatedChildOpened
        }

        // ------------------------------------------------------------------
        // Name
        // The party, the version, the named party, then that it is not named
        // in that role already.
        // ------------------------------------------------------------------

        transition NameUnbound {
            per_phase [Absent, Held]
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "unbound" { actor == WorkResponsibilityActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ActorRequired }
        }

        transition NameNoPart {
            per_phase [Absent, Held]
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "no_part" { actor == WorkResponsibilityActorRelation::Neither }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityNotFound }
        }

        transition NameNoResponsibility {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "a_party" { actor == WorkResponsibilityActorRelation::Responsible || actor == WorkResponsibilityActorRelation::Participant }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityNotFound }
        }

        transition NameNotResponsible {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "participant" { actor == WorkResponsibilityActorRelation::Participant }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotResponsible }
        }

        transition NameStale {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "another_version" { expected_version != self.version }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::StaleRegisterVersion }
        }

        transition NamePartyOfAnotherGraph {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "another_graph" { party_kind == WorkResponsibilityPartyKind::Counterpart }
            update {}
            to Held
            emit InputInvalid { reason: WorkResponsibilityLifecycleInvalid::PartyOfAnotherGraph }
        }

        transition NameMemberNoHost {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotLive }
        }

        transition NameNeedsSeat {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "seat_not_asked" { seat == WorkResponsibilitySeatAnswer::NotAsked }
            update {}
            to Held
            emit FactsRequired { facts: WorkResponsibilityFactsNeeded::PartySeat }
        }

        transition NameMemberNotSeated {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "not_seated" { seat == WorkResponsibilitySeatAnswer::NotSeated }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ParticipantNotSeated }
        }

        transition NameSeatNotKnown {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "seat_not_known" { seat == WorkResponsibilitySeatAnswer::NotKnown }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotKnown }
        }

        transition NameExists {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "named_already" { already_named }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ParticipantExists }
        }

        transition Name {
            on input Name { actor, expected_version, party_kind, host_answers_installed, seat, already_named }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "not_named_yet" { already_named == false }
            update {
                self.version += 1;
            }
            to Held
            emit ResponsibilityMoved { version: self.version }
            emit ParticipantNamed
        }

        // ------------------------------------------------------------------
        // BindDecider
        // The party, the version, the named party, then the host's answer about
        // its grant: no party is recorded as a decider on a name.
        // ------------------------------------------------------------------

        transition BindDeciderUnbound {
            per_phase [Absent, Held]
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "unbound" { actor == WorkResponsibilityActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ActorRequired }
        }

        transition BindDeciderNoPart {
            per_phase [Absent, Held]
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "no_part" { actor == WorkResponsibilityActorRelation::Neither }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityNotFound }
        }

        transition BindDeciderNoResponsibility {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "a_party" { actor == WorkResponsibilityActorRelation::Responsible || actor == WorkResponsibilityActorRelation::Participant }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ResponsibilityNotFound }
        }

        transition BindDeciderNotResponsible {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "participant" { actor == WorkResponsibilityActorRelation::Participant }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotResponsible }
        }

        transition BindDeciderStale {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "another_version" { expected_version != self.version }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::StaleRegisterVersion }
        }

        transition BindDeciderPartyOfAnotherGraph {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "another_graph" { party_kind == WorkResponsibilityPartyKind::Counterpart }
            update {}
            to Held
            emit InputInvalid { reason: WorkResponsibilityLifecycleInvalid::PartyOfAnotherGraph }
        }

        transition BindDeciderMemberNoHost {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotLive }
        }

        transition BindDeciderNeedsSeat {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "seat_not_asked" { seat == WorkResponsibilitySeatAnswer::NotAsked }
            update {}
            to Held
            emit FactsRequired { facts: WorkResponsibilityFactsNeeded::PartySeat }
        }

        transition BindDeciderMemberNotSeated {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "not_seated" { seat == WorkResponsibilitySeatAnswer::NotSeated }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ParticipantNotSeated }
        }

        transition BindDeciderSeatNotKnown {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_member" { party_kind == WorkResponsibilityPartyKind::Member }
            guard "host_answers" { host_answers_installed }
            guard "seat_not_known" { seat == WorkResponsibilitySeatAnswer::NotKnown }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotKnown }
        }

        transition BindDeciderNoHost {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "a_principal" { party_kind == WorkResponsibilityPartyKind::Principal }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotLive }
        }

        transition BindDeciderNeedsGrant {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "host_answers" { host_answers_installed }
            guard "grant_not_asked" { grant == WorkResponsibilityGrantAnswer::NotAsked }
            update {}
            to Held
            emit FactsRequired { facts: WorkResponsibilityFactsNeeded::DecisionGrant }
        }

        transition BindDeciderNotGranted {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "host_answers" { host_answers_installed }
            guard "not_granted" { grant == WorkResponsibilityGrantAnswer::NotGranted }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotLive }
        }

        transition BindDeciderGrantNotKnown {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "host_answers" { host_answers_installed }
            guard "grant_not_known" { grant == WorkResponsibilityGrantAnswer::NotKnown }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotKnown }
        }

        transition BindDecider {
            on input BindDecider { actor, expected_version, party_kind, host_answers_installed, seat, grant }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "this_version" { expected_version == self.version }
            guard "party_pinned" { party_pinned(party_kind, host_answers_installed, seat) }
            guard "host_answers" { host_answers_installed }
            guard "granted" { grant == WorkResponsibilityGrantAnswer::Granted }
            update {
                self.version += 1;
                self.decider_bound = true;
            }
            to Held
            emit ResponsibilityMoved { version: self.version }
            emit DeciderBound
        }

        // ------------------------------------------------------------------
        // TakeOver
        // The bound actor, that it is an owner of this graph, that it is not the
        // responsible party already, the host's answer about the succession, and
        // the version only then: nobody but the successor learns it. Where no
        // responsibility stands nobody succeeds: the answer is the same, so the
        // input tells a stranger nothing. Then the use of the succession: the
        // host writes in its record that the row is used BEFORE the take-over
        // is made, and the take-over is made only on a use that is written.
        // A row the host answers as used already asks no second use: the
        // take-over is made where the register holds none made on that
        // generation, and the succession is spent where it holds one.
        // ------------------------------------------------------------------

        transition TakeOverUnbound {
            per_phase [Absent, Held]
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "unbound" { actor == WorkResponsibilityActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::ActorRequired }
        }

        transition TakeOverByAnotherGraph {
            per_phase [Absent, Held]
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "bound" { actor != WorkResponsibilityActorRelation::Unbound }
            guard "another_graph" { actor_kind == WorkResponsibilityPartyKind::Counterpart }
            update {}
            to Absent
            emit InputInvalid { reason: WorkResponsibilityLifecycleInvalid::PartyOfAnotherGraph }
        }

        transition TakeOverOfNothing {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "bound" { actor != WorkResponsibilityActorRelation::Unbound }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            update {}
            to Absent
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotTheSuccessor }
        }

        transition TakeOverByResponsible {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "responsible" { actor == WorkResponsibilityActorRelation::Responsible }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotTheSuccessor }
        }

        transition TakeOverNoHost {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotTheSuccessor }
        }

        transition TakeOverNeedsSuccession {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "succession_not_asked" { succession == WorkResponsibilitySuccessionAnswer::NotAsked }
            update {}
            to Held
            emit FactsRequired { facts: WorkResponsibilityFactsNeeded::Succession }
        }

        transition TakeOverNotSucceeding {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "does_not_succeed" { succession == WorkResponsibilitySuccessionAnswer::DoesNotSucceed }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotTheSuccessor }
        }

        transition TakeOverSuccessionNotKnown {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "succession_not_known" { succession == WorkResponsibilitySuccessionAnswer::NotKnown }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotKnown }
        }

        transition TakeOverStale {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "succeeds_or_used" {
                succession == WorkResponsibilitySuccessionAnswer::Succeeds
                || succession == WorkResponsibilitySuccessionAnswer::Used
            }
            guard "another_version" { expected_version != self.version }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::StaleRegisterVersion }
        }

        // The party succeeds and names the version that stands: the use of
        // the succession is asked of the host, before anything is taken
        // over. A stale take-over asks no use.
        transition TakeOverNeedsTheUse {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "succeeds" { succession == WorkResponsibilitySuccessionAnswer::Succeeds }
            guard "this_version" { expected_version == self.version }
            guard "use_not_asked" { succession_use == WorkResponsibilitySuccessionUse::NotAsked }
            update {}
            to Held
            emit FactsRequired { facts: WorkResponsibilityFactsNeeded::SuccessionUse }
        }

        // The host's record refused the use, or the host serves none: the
        // succession gives nothing now.
        transition TakeOverUseRefused {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "succeeds" { succession == WorkResponsibilitySuccessionAnswer::Succeeds }
            guard "this_version" { expected_version == self.version }
            guard "use_refused_or_not_served" {
                succession_use == WorkResponsibilitySuccessionUse::Refused
                || succession_use == WorkResponsibilitySuccessionUse::NotServed
            }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotLive }
        }

        // The host could not say whether the use is written: nothing is
        // taken over, and the same input is made again.
        transition TakeOverUseNotKnown {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "succeeds" { succession == WorkResponsibilitySuccessionAnswer::Succeeds }
            guard "this_version" { expected_version == self.version }
            guard "use_not_known" { succession_use == WorkResponsibilitySuccessionUse::NotKnown }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::AuthorityNotKnown }
        }

        // The host's row was used and the register holds a take-over made
        // on that generation: the succession is spent.
        transition TakeOverOnASpentSuccession {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "used" { succession == WorkResponsibilitySuccessionAnswer::Used }
            guard "this_version" { expected_version == self.version }
            guard "a_take_over_was_made_on_it" { generation_taken }
            update {}
            to Held
            emit InputRefused { reason: WorkResponsibilityLifecycleRefusal::NotTheSuccessor }
        }

        // The host's row was used and the register holds no take-over made
        // on that generation: the use was written for a take-over that was
        // never made (its answer was lost, or its commit did not stand).
        // The same party completes it; no second use is asked.
        transition TakeOverOnAWrittenUse {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "used" { succession == WorkResponsibilitySuccessionAnswer::Used }
            guard "this_version" { expected_version == self.version }
            guard "no_take_over_was_made_on_it" { generation_taken == false }
            update {
                self.version += 1;
            }
            to Held
            emit ResponsibilityMoved { version: self.version }
            emit ResponsibilityTakenOver
        }

        transition TakeOver {
            on input TakeOver { actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken }
            guard "held" { self.lifecycle_phase == Phase::Held }
            guard "not_the_responsible_party" { actor == WorkResponsibilityActorRelation::Participant || actor == WorkResponsibilityActorRelation::Neither }
            guard "of_this_graph" { actor_kind != WorkResponsibilityPartyKind::Counterpart }
            guard "host_answers" { host_answers_installed }
            guard "succeeds" { succession == WorkResponsibilitySuccessionAnswer::Succeeds }
            guard "this_version" { expected_version == self.version }
            guard "the_use_is_written" { succession_use == WorkResponsibilitySuccessionUse::Written }
            update {
                self.version += 1;
            }
            to Held
            emit ResponsibilityMoved { version: self.version }
            emit ResponsibilityTakenOver
        }

        // ------------------------------------------------------------------
        // RecordProposalStep
        // A proposal, an answer or a ruling on this responsibility committed:
        // it takes the responsibility's next version.
        // ------------------------------------------------------------------

        transition RecordProposalStepNoResponsibility {
            on input RecordProposalStep {}
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            update {}
            to Absent
            emit InputInvalid { reason: WorkResponsibilityLifecycleInvalid::NoResponsibilityToAdvance }
        }

        transition RecordProposalStep {
            on input RecordProposalStep {}
            guard "held" { self.lifecycle_phase == Phase::Held }
            update {
                self.version += 1;
            }
            to Held
            emit ResponsibilityMoved { version: self.version }
        }
    }
}
