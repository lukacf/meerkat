//! Canonical lifecycle authority for ONE proposal of the responsibility
//! register and the ruling on it.
//!
//! A proposal is a question put to the decider of a responsibility. The
//! parties that take part answer it; the decider rules on it; a later
//! ruling can replace that ruling. This machine owns which of those
//! happens, by whom, at which version of the responsibility, and on which
//! facts: the record's phase (absent, proposed, ruled, superseded, revoked, spent, deleted) and
//! whether its ruling replaced another.
//!
//! # Scope discipline
//!
//! Record-scoped: one machine state per proposal, rebuilt from the stored
//! proposal and its ruling. Host-free and store-free: every input carries
//! what the shell read as raw facts, and the guards decide. The machine
//! does NOT own:
//!
//! - **Storage.** Whether a key is a replay or a conflict, the lookup of
//!   the records, a race lost inside a commit. A proposal is looked up
//!   under the responsibility the input names, as the caller takes part in
//!   it: a proposal of another responsibility, and any record named by a
//!   caller that takes no part, is no record there, and the machine is
//!   asked at `Absent`. The ruling a ruling replaces is looked up under
//!   that same responsibility too: a ruling of another responsibility is
//!   no record there, neither it nor its proposal is read, and the machine
//!   is asked at `Absent`. The fact `of_this_responsibility` is stated all
//!   the same and its `another_responsibility` arm stays, so the machine's
//!   answer is total and does not rest on how the shell looked the record
//!   up.
//! - **The request's shape.** The length of a question, an answer, a
//!   statement and an exception.
//! - **Identity and inclusion.** It holds no party, no scope and no work.
//!   The shell compares the bound actor with the parties of the
//!   responsibility and reports the relation; it reports whether the
//!   decider's bound scope covers the proposal's, whether the work the
//!   proposal affects is under the responsibility, whether every exception
//!   is about affected work, and whether a replacement covers the replaced
//!   ruling's scope and affected work. Each is a comparison of typed values
//!   and never a reading of text.
//! - **The responsibility's own lifecycle.** Who is responsible, who was
//!   named, who is bound as the decider, and the responsibility's version,
//!   which the inputs state as read.
//!
//! # What it decides
//!
//! - A party that takes part (responsible, decider, consulted, informed)
//!   proposes and answers. An answer leaves the proposal as it is: it
//!   tells, and decides nothing.
//! - Only the decider rules. The responsible party and a consulted or an
//!   informed participant are refused `not_the_decider` in every phase,
//!   before the version, the proposal and the host are looked at.
//! - A ruling needs the proposal within the decider's bound scope, its
//!   exceptions within the affected work, a replaced ruling that is
//!   operative on the same responsibility and covered by the proposal (in
//!   scope and in affected work: a replacement takes nothing out of force
//!   that it does not decide), and the host's answer that the decider
//!   holds a grant for it.
//! - A replaced ruling moves to superseded: it is never
//!   absent again, never proposed again and never ruled again.
//!
//! - The original decider, still bound and granted, may revoke an
//!   operative ruling or spend an eligible one-time approval. Neither
//!   step erases a record or revives what the ruling replaced. Only a
//!   soft deletion is available afterwards, with the same authority.
//!
//! # Staging discipline
//!
//! The host is asked last, so that a caller that is not the decider causes
//! no question. Where everything before the host holds and the grant was
//! not asked, the machine answers `FactsRequired` naming the grant and
//! moves nothing; the shell asks the host and asks the machine again.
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

/// How the bound actor of an input relates to the responsibility the
/// proposal was made on. The shell compares parties whole, a pinned seat
/// included. For a proposal and an answer it reports the first role the
/// party has in the order responsible, decider, consulted, informed (the
/// role the input is recorded with); for a ruling it reports the decider
/// wherever the party is the decider the host bound, whatever else it is.
/// It decides nothing with it.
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
pub enum WorkRulingActorRelation {
    /// The service is bound to no actor.
    #[default]
    Unbound,
    /// The bound actor is the responsible party.
    Responsible,
    /// The bound actor is the decider the host bound.
    Decider,
    /// The bound actor is a consulted participant.
    Consulted,
    /// The bound actor is an informed participant.
    Informed,
    /// The bound actor takes no part in the responsibility.
    Neither,
}

/// A step requested on a ruling without a replacement.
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
pub enum WorkRulingWithdrawal {
    /// The original decider withdraws the ruling.
    #[default]
    Revoke,
    /// Record a one-time use.
    Spend,
    /// Keep the record in the audit history only.
    Delete,
}

/// The ruling a new ruling names as the one it replaces, as the machine of
/// that ruling's own record answered the replacement.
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
pub enum WorkRulingReplaced {
    /// The ruling names none.
    #[default]
    Nothing,
    /// The named ruling is operative on the same responsibility.
    Operative,
    /// The named ruling is not: there is none, it is of another
    /// responsibility, it is not ruled yet or it was replaced already.
    NotOperative,
}

/// What the host answers about the decider's grant for the proposal's
/// scope and the responsibility's work.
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
pub enum WorkRulingGrantAnswer {
    /// The host was not asked.
    #[default]
    NotAsked,
    /// The decider holds a grant that covers it.
    Granted,
    /// The host read its grants, and none does.
    NotGranted,
    /// The host could not read what the answer stands on.
    NotKnown,
}

/// Why an input was refused. Each member is one wire code of the register
/// service, by name; the machine adds none.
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
pub enum WorkRulingLifecycleRefusal {
    /// `actor_required`
    #[default]
    ActorRequired,
    /// `responsibility_not_found`
    ResponsibilityNotFound,
    /// `not_the_decider`
    NotTheDecider,
    /// `stale_register_version`
    StaleRegisterVersion,
    /// `proposal_not_found`
    ProposalNotFound,
    /// `proposal_not_open`
    ProposalNotOpen,
    /// `outside_decider_scope`
    OutsideDeciderScope,
    /// `work_not_under_responsibility`
    WorkNotUnderResponsibility,
    /// `ruling_not_operative`
    RulingNotOperative,
    /// `authority_not_live`
    AuthorityNotLive,
    /// `authority_not_known`
    AuthorityNotKnown,
    /// `replacement_too_narrow`
    ReplacementTooNarrow,
}

/// Why an input is no input of a proposal's lifecycle at all: what the
/// register service answers as a fault of its own, not as a refusal code.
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
pub enum WorkRulingLifecycleInvalid {
    /// A proposal creates its record; it is no input of an existing one.
    #[default]
    ProposalAlreadyMade,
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
pub enum WorkRulingFactsNeeded {
    /// The host's answer about the decider's grant for the proposal's
    /// scope and the responsibility's work.
    #[default]
    DecisionGrant,
}

machine! {
    machine WorkRulingLifecycleMachine {
        version: 2,
        rust: "self" / "catalog::dsl::work_ruling_lifecycle",

        state {
            lifecycle_phase: WorkRulingLifecyclePhase,
            // Whether the ruling on this proposal replaced another ruling.
            // Set by the ruling; never moves afterwards.
            replaced_another: bool,
        }

        init(Absent) {
            replaced_another = false,
        }

        terminal [Deleted]

        phase WorkRulingLifecyclePhase {
            // No proposal stands under this id.
            Absent,
            // Put to the decider; answers are taken.
            Proposed,
            // The decider ruled; the ruling is operative.
            Ruled,
            // A later ruling replaced the ruling. The record is kept as it
            // was ruled.
            Superseded,
            // Withdrawn by its original decider.
            Revoked,
            // Consumed by one identified action.
            Spent,
            // Hidden from the active ledger. Every earlier step remains.
            Deleted,
        }

        input WorkRulingLifecycleInput {
            // A party puts a question to the decider. `affects_under` says
            // whether every piece of work the proposal affects is the
            // responsibility's own or delegated under it.
            Propose {
                actor: Enum<WorkRulingActorRelation>,
                expected_version: u64,
                responsibility_version: u64,
                affects_under: bool
            },
            // A party answers the proposal.
            Answer {
                actor: Enum<WorkRulingActorRelation>,
                expected_version: u64,
                responsibility_version: u64
            },
            // The decider rules. `scope_within_binding` says whether the
            // decider's bound scope covers the proposal's;
            // `exceptions_within` whether every exception that names work
            // names work the proposal affects; `replaces` what the ruling
            // names as the one it replaces; `replacement_covers` whether
            // the proposal covers that ruling: its scope covers that
            // ruling's scope and the work it affects includes all the work
            // that ruling affects (it means nothing where none is named).
            Rule {
                actor: Enum<WorkRulingActorRelation>,
                expected_version: u64,
                responsibility_version: u64,
                scope_within_binding: bool,
                exceptions_within: bool,
                replaces: Enum<WorkRulingReplaced>,
                replacement_covers: bool,
                host_answers_installed: bool,
                grant: Enum<WorkRulingGrantAnswer>
            },
            // A later ruling names this record's ruling as the one it
            // replaces. No party's act of its own: the commit of the
            // replacing ruling makes it. `of_this_responsibility` compares
            // the two rulings' responsibilities; the shell finds the
            // replaced ruling under the input's own responsibility, so it
            // states true for every record it finds.
            Supersede { of_this_responsibility: bool },
            // Change a ruling without a replacement. The actor
            // must match both the current binding and the original record.
            // Only spending depends on the approval's one-time terms.
            Withdraw {
                actor: Enum<WorkRulingActorRelation>,
                expected_version: u64,
                responsibility_version: u64,
                original_decider: bool,
                scope_within_binding: bool,
                action: Enum<WorkRulingWithdrawal>,
                spendable: bool,
                grant: Enum<WorkRulingGrantAnswer>
            },
        }

        effect WorkRulingLifecycleEffect {
            // The record moved to this phase.
            RulingMoved { to: WorkRulingLifecyclePhase },
            // An answer is recorded with the proposal.
            AnswerRecorded,
            // The ruling replaces another: that ruling's own record is
            // moved to superseded in the same commit.
            ReplacedRulingSuperseded,
            // The input is refused with this code.
            InputRefused { reason: Enum<WorkRulingLifecycleRefusal> },
            // The input is no input of a proposal's lifecycle.
            InputInvalid { reason: Enum<WorkRulingLifecycleInvalid> },
            // Nothing is decided yet: read this, and ask again.
            FactsRequired { facts: Enum<WorkRulingFactsNeeded> },
        }

        // The actor takes part in the responsibility.
        helper takes_part(actor: WorkRulingActorRelation) -> bool {
            actor != WorkRulingActorRelation::Unbound
                && actor != WorkRulingActorRelation::Neither
        }

        // The actor takes part and is not the decider.
        helper takes_part_without_deciding(actor: WorkRulingActorRelation) -> bool {
            actor == WorkRulingActorRelation::Responsible
                || actor == WorkRulingActorRelation::Consulted
                || actor == WorkRulingActorRelation::Informed
        }

        // What a ruling replaces is admitted: nothing, or an operative
        // ruling the proposal's scope covers.
        helper replacement_admitted(
            replaces: WorkRulingReplaced,
            replacement_covers: bool
        ) -> bool {
            replaces == WorkRulingReplaced::Nothing
                || (replaces == WorkRulingReplaced::Operative && replacement_covers)
        }

        // Before a ruling nothing was replaced.
        invariant only_a_ruling_replaces {
            (
                self.lifecycle_phase != Phase::Absent
                && self.lifecycle_phase != Phase::Proposed
            )
            || self.replaced_another == false
        }

        // The moves and what they carry: the service persists them in one
        // commit.
        disposition RulingMoved => local seam OwnerRealizationOnly,
        disposition AnswerRecorded => local seam OwnerRealizationOnly,
        disposition ReplacedRulingSuperseded => local seam OwnerRealizationOnly,
        // Verdicts: the service mirrors them as its typed answer.
        disposition InputRefused => local seam SurfaceResultAlignment,
        disposition InputInvalid => local seam SurfaceResultAlignment,
        disposition FactsRequired => local seam SurfaceResultAlignment,

        // ------------------------------------------------------------------
        // Propose
        // The party, the version, then the work the proposal affects.
        // ------------------------------------------------------------------

        transition ProposeUnbound {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Propose { actor, expected_version, responsibility_version, affects_under }
            guard "unbound" { actor == WorkRulingActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ActorRequired }
        }

        transition ProposeNoPart {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Propose { actor, expected_version, responsibility_version, affects_under }
            guard "no_part" { actor == WorkRulingActorRelation::Neither }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ResponsibilityNotFound }
        }

        transition ProposeStale {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Propose { actor, expected_version, responsibility_version, affects_under }
            guard "takes_part" { takes_part(actor) }
            guard "another_version" { expected_version != responsibility_version }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::StaleRegisterVersion }
        }

        transition ProposeOnExisting {
            per_phase [Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Propose { actor, expected_version, responsibility_version, affects_under }
            guard "takes_part" { takes_part(actor) }
            guard "this_version" { expected_version == responsibility_version }
            update {}
            to Proposed
            emit InputInvalid { reason: WorkRulingLifecycleInvalid::ProposalAlreadyMade }
        }

        transition ProposeWorkNotUnder {
            on input Propose { actor, expected_version, responsibility_version, affects_under }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "takes_part" { takes_part(actor) }
            guard "this_version" { expected_version == responsibility_version }
            guard "work_elsewhere" { affects_under == false }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::WorkNotUnderResponsibility }
        }

        transition Propose {
            on input Propose { actor, expected_version, responsibility_version, affects_under }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "takes_part" { takes_part(actor) }
            guard "this_version" { expected_version == responsibility_version }
            guard "work_under" { affects_under }
            update {}
            to Proposed
            emit RulingMoved { to: WorkRulingLifecyclePhase::Proposed }
        }

        // ------------------------------------------------------------------
        // Answer
        // The party, the version, then the proposal's state. An answer
        // leaves the proposal as it is.
        // ------------------------------------------------------------------

        transition AnswerUnbound {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Answer { actor, expected_version, responsibility_version }
            guard "unbound" { actor == WorkRulingActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ActorRequired }
        }

        transition AnswerNoPart {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Answer { actor, expected_version, responsibility_version }
            guard "no_part" { actor == WorkRulingActorRelation::Neither }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ResponsibilityNotFound }
        }

        transition AnswerStale {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Answer { actor, expected_version, responsibility_version }
            guard "takes_part" { takes_part(actor) }
            guard "another_version" { expected_version != responsibility_version }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::StaleRegisterVersion }
        }

        transition AnswerNoProposal {
            on input Answer { actor, expected_version, responsibility_version }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "takes_part" { takes_part(actor) }
            guard "this_version" { expected_version == responsibility_version }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ProposalNotFound }
        }

        transition AnswerNotOpen {
            per_phase [Ruled, Superseded, Revoked, Spent, Deleted]
            on input Answer { actor, expected_version, responsibility_version }
            guard "takes_part" { takes_part(actor) }
            guard "this_version" { expected_version == responsibility_version }
            update {}
            to Ruled
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ProposalNotOpen }
        }

        transition Answer {
            on input Answer { actor, expected_version, responsibility_version }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "takes_part" { takes_part(actor) }
            guard "this_version" { expected_version == responsibility_version }
            update {}
            to Proposed
            emit AnswerRecorded
        }

        // ------------------------------------------------------------------
        // Rule
        // Who rules comes first: a party that is not the decider is told so
        // whatever the version and the proposal are. Then the version, the
        // proposal's state, the decider's scope, the exceptions, what the
        // ruling replaces, and the host last.
        // ------------------------------------------------------------------

        transition RuleUnbound {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "unbound" { actor == WorkRulingActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ActorRequired }
        }

        transition RuleNoPart {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "no_part" { actor == WorkRulingActorRelation::Neither }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ResponsibilityNotFound }
        }

        transition RuleNotDecider {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "not_the_decider" { takes_part_without_deciding(actor) }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::NotTheDecider }
        }

        transition RuleStale {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "another_version" { expected_version != responsibility_version }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::StaleRegisterVersion }
        }

        transition RuleNoProposal {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "absent" { self.lifecycle_phase == Phase::Absent }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ProposalNotFound }
        }

        transition RuleNotOpen {
            per_phase [Ruled, Superseded, Revoked, Spent, Deleted]
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            update {}
            to Ruled
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ProposalNotOpen }
        }

        transition RuleOutsideScope {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "outside_the_bound_scope" { scope_within_binding == false }
            update {}
            to Proposed
            emit InputRefused { reason: WorkRulingLifecycleRefusal::OutsideDeciderScope }
        }

        transition RuleExceptionOutside {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "an_exception_about_other_work" { exceptions_within == false }
            update {}
            to Proposed
            emit InputRefused { reason: WorkRulingLifecycleRefusal::WorkNotUnderResponsibility }
        }

        transition RuleReplacedNotOperative {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "exceptions_about_affected_work" { exceptions_within }
            guard "replaced_is_not_operative" { replaces == WorkRulingReplaced::NotOperative }
            update {}
            to Proposed
            emit InputRefused { reason: WorkRulingLifecycleRefusal::RulingNotOperative }
        }

        transition RuleReplacementTooNarrow {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "exceptions_about_affected_work" { exceptions_within }
            guard "replaced_is_operative" { replaces == WorkRulingReplaced::Operative }
            guard "replaced_decided_more" { replacement_covers == false }
            update {}
            to Proposed
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ReplacementTooNarrow }
        }

        transition RuleNoHost {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "exceptions_about_affected_work" { exceptions_within }
            guard "replacement_admitted" { replacement_admitted(replaces, replacement_covers) }
            guard "no_host_answers" { host_answers_installed == false }
            update {}
            to Proposed
            emit InputRefused { reason: WorkRulingLifecycleRefusal::AuthorityNotLive }
        }

        transition RuleNeedsGrant {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "exceptions_about_affected_work" { exceptions_within }
            guard "replacement_admitted" { replacement_admitted(replaces, replacement_covers) }
            guard "host_answers" { host_answers_installed }
            guard "grant_not_asked" { grant == WorkRulingGrantAnswer::NotAsked }
            update {}
            to Proposed
            emit FactsRequired { facts: WorkRulingFactsNeeded::DecisionGrant }
        }

        transition RuleNotGranted {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "exceptions_about_affected_work" { exceptions_within }
            guard "replacement_admitted" { replacement_admitted(replaces, replacement_covers) }
            guard "host_answers" { host_answers_installed }
            guard "not_granted" { grant == WorkRulingGrantAnswer::NotGranted }
            update {}
            to Proposed
            emit InputRefused { reason: WorkRulingLifecycleRefusal::AuthorityNotLive }
        }

        transition RuleGrantNotKnown {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "exceptions_about_affected_work" { exceptions_within }
            guard "replacement_admitted" { replacement_admitted(replaces, replacement_covers) }
            guard "host_answers" { host_answers_installed }
            guard "grant_not_known" { grant == WorkRulingGrantAnswer::NotKnown }
            update {}
            to Proposed
            emit InputRefused { reason: WorkRulingLifecycleRefusal::AuthorityNotKnown }
        }

        transition RuleFirst {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "exceptions_about_affected_work" { exceptions_within }
            guard "replaces_nothing" { replaces == WorkRulingReplaced::Nothing }
            guard "host_answers" { host_answers_installed }
            guard "granted" { grant == WorkRulingGrantAnswer::Granted }
            update {}
            to Ruled
            emit RulingMoved { to: WorkRulingLifecyclePhase::Ruled }
        }

        transition RuleReplacing {
            on input Rule { actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant }
            guard "proposed" { self.lifecycle_phase == Phase::Proposed }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "exceptions_about_affected_work" { exceptions_within }
            guard "replaced_is_operative" { replaces == WorkRulingReplaced::Operative }
            guard "replacement_decides_as_much" { replacement_covers }
            guard "host_answers" { host_answers_installed }
            guard "granted" { grant == WorkRulingGrantAnswer::Granted }
            update {
                self.replaced_another = true;
            }
            to Ruled
            emit RulingMoved { to: WorkRulingLifecyclePhase::Ruled }
            emit ReplacedRulingSuperseded
        }

        // ------------------------------------------------------------------
        // Supersede
        // Only an operative ruling of the same responsibility is replaced,
        // and it stays in the register as it was ruled.
        // ------------------------------------------------------------------

        transition SupersedeNotOperative {
            per_phase [Absent, Proposed, Superseded, Revoked, Spent, Deleted]
            on input Supersede { of_this_responsibility }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::RulingNotOperative }
        }

        transition SupersedeOfAnotherResponsibility {
            on input Supersede { of_this_responsibility }
            guard "ruled" { self.lifecycle_phase == Phase::Ruled }
            guard "another_responsibility" { of_this_responsibility == false }
            update {}
            to Ruled
            emit InputRefused { reason: WorkRulingLifecycleRefusal::RulingNotOperative }
        }

        transition Supersede {
            on input Supersede { of_this_responsibility }
            guard "ruled" { self.lifecycle_phase == Phase::Ruled }
            guard "this_responsibility" { of_this_responsibility }
            update {}
            to Superseded
            emit RulingMoved { to: WorkRulingLifecyclePhase::Superseded }
        }

        // Withdrawal. Resolve identity and version before the ruling and
        // its terms, then require a current grant held through the write.

        transition WithdrawUnbound {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "unbound" { actor == WorkRulingActorRelation::Unbound }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ActorRequired }
        }

        transition WithdrawNoPart {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "no_part" { actor == WorkRulingActorRelation::Neither }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::ResponsibilityNotFound }
        }

        transition WithdrawNotDecider {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "not_the_decider" { takes_part_without_deciding(actor) }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::NotTheDecider }
        }

        transition WithdrawStale {
            per_phase [Absent, Proposed, Ruled, Superseded, Revoked, Spent, Deleted]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "another_version" { expected_version != responsibility_version }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::StaleRegisterVersion }
        }

        transition WithdrawNotOperative {
            per_phase [Absent, Proposed, Deleted]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            update {}
            to Absent
            emit InputRefused { reason: WorkRulingLifecycleRefusal::RulingNotOperative }
        }

        transition WithdrawAnotherDecidersRuling {
            per_phase [Ruled, Superseded, Revoked, Spent]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "another_decider" { original_decider == false }
            update {}
            to Ruled
            emit InputRefused { reason: WorkRulingLifecycleRefusal::NotTheDecider }
        }

        transition WithdrawOutsideScope {
            per_phase [Ruled, Superseded, Revoked, Spent]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "outside_the_bound_scope" { scope_within_binding == false }
            update {}
            to Ruled
            emit InputRefused { reason: WorkRulingLifecycleRefusal::OutsideDeciderScope }
        }

        transition WithdrawHistorical {
            per_phase [Superseded, Revoked, Spent]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "retain_history" { action != WorkRulingWithdrawal::Delete }
            update {}
            to Superseded
            emit InputRefused { reason: WorkRulingLifecycleRefusal::RulingNotOperative }
        }

        transition SpendUnavailable {
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "ruled" { self.lifecycle_phase == Phase::Ruled }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "spend" { action == WorkRulingWithdrawal::Spend }
            guard "not_spendable" { spendable == false }
            update {}
            to Ruled
            emit InputRefused { reason: WorkRulingLifecycleRefusal::RulingNotOperative }
        }

        transition WithdrawNeedsGrant {
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "ruled" { self.lifecycle_phase == Phase::Ruled }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "terms_allow" { action != WorkRulingWithdrawal::Spend || spendable }
            guard "grant_not_asked" { grant == WorkRulingGrantAnswer::NotAsked }
            update {}
            to Ruled
            emit FactsRequired { facts: WorkRulingFactsNeeded::DecisionGrant }
        }

        transition DeleteNeedsGrant {
            per_phase [Superseded, Revoked, Spent]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "delete" { action == WorkRulingWithdrawal::Delete }
            guard "grant_not_asked" { grant == WorkRulingGrantAnswer::NotAsked }
            update {}
            to Superseded
            emit FactsRequired { facts: WorkRulingFactsNeeded::DecisionGrant }
        }

        transition WithdrawNotGranted {
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "ruled" { self.lifecycle_phase == Phase::Ruled }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "terms_allow" { action != WorkRulingWithdrawal::Spend || spendable }
            guard "grant_not_granted" { grant == WorkRulingGrantAnswer::NotGranted }
            update {}
            to Ruled
            emit InputRefused { reason: WorkRulingLifecycleRefusal::AuthorityNotLive }
        }

        transition DeleteNotGranted {
            per_phase [Superseded, Revoked, Spent]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "delete" { action == WorkRulingWithdrawal::Delete }
            guard "grant_not_granted" { grant == WorkRulingGrantAnswer::NotGranted }
            update {}
            to Superseded
            emit InputRefused { reason: WorkRulingLifecycleRefusal::AuthorityNotLive }
        }

        transition WithdrawGrantNotKnown {
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "ruled" { self.lifecycle_phase == Phase::Ruled }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "terms_allow" { action != WorkRulingWithdrawal::Spend || spendable }
            guard "grant_not_known" { grant == WorkRulingGrantAnswer::NotKnown }
            update {}
            to Ruled
            emit InputRefused { reason: WorkRulingLifecycleRefusal::AuthorityNotKnown }
        }

        transition DeleteGrantNotKnown {
            per_phase [Superseded, Revoked, Spent]
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "delete" { action == WorkRulingWithdrawal::Delete }
            guard "grant_not_known" { grant == WorkRulingGrantAnswer::NotKnown }
            update {}
            to Superseded
            emit InputRefused { reason: WorkRulingLifecycleRefusal::AuthorityNotKnown }
        }

        transition Revoke {
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "ruled" { self.lifecycle_phase == Phase::Ruled }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "granted" { grant == WorkRulingGrantAnswer::Granted }
            guard "revoke" { action == WorkRulingWithdrawal::Revoke }
            update {}
            to Revoked
            emit RulingMoved { to: WorkRulingLifecyclePhase::Revoked }
        }

        transition Spend {
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "ruled" { self.lifecycle_phase == Phase::Ruled }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "granted" { grant == WorkRulingGrantAnswer::Granted }
            guard "spend" { action == WorkRulingWithdrawal::Spend }
            guard "spendable" { spendable }
            update {}
            to Spent
            emit RulingMoved { to: WorkRulingLifecyclePhase::Spent }
        }

        transition Delete {
            on input Withdraw { actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant }
            guard "recorded" {
                self.lifecycle_phase == Phase::Ruled || self.lifecycle_phase == Phase::Superseded
                    || self.lifecycle_phase == Phase::Revoked || self.lifecycle_phase == Phase::Spent
            }
            guard "decider" { actor == WorkRulingActorRelation::Decider }
            guard "this_version" { expected_version == responsibility_version }
            guard "original_decider" { original_decider }
            guard "within_the_bound_scope" { scope_within_binding }
            guard "granted" { grant == WorkRulingGrantAnswer::Granted }
            guard "delete" { action == WorkRulingWithdrawal::Delete }
            update {}
            to Deleted
            emit RulingMoved { to: WorkRulingLifecyclePhase::Deleted }
        }
    }
}
