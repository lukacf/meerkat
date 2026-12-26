//! The register service's way to the generated lifecycle machines.
//!
//! Which input is legal, by whom, at which version of the responsibility
//! and on which facts is decided by `WorkRulingLifecycleMachine` for a
//! proposal and the ruling on it, and nowhere else. This module rebuilds
//! one machine state from the stored records, states the facts the shell
//! read as the machine's raw inputs, and turns the machine's typed answer
//! into the service's. It decides nothing: a comparison it makes (two
//! parties, two scopes, a piece of work in a list) is handed to the machine
//! as it came out.

use crate::WorkGraphError;
use crate::machines::work_ruling_lifecycle as kernel;
use crate::order::WorkOrderParty;
use crate::register::{
    WorkDecisionGrantAnswer, WorkProposal, WorkProposalState, WorkRegisterError,
    WorkRegisterRefusal, WorkRegisterRole, WorkResponsibility, WorkRuling, WorkRulingState,
};

pub(crate) use kernel::{
    WorkRulingActorRelation as ActorRelation, WorkRulingFactsNeeded as FactsNeeded,
    WorkRulingGrantAnswer as GrantAnswer, WorkRulingLifecycleInput as RulingInput,
    WorkRulingLifecycleMachineState as RulingMachineState, WorkRulingLifecyclePhase as RulingPhase,
    WorkRulingReplaced as Replaced, WorkRulingWithdrawal as Withdrawal,
};

/// A fault of the service against the machine or of a stored record:
/// never an answer about the register.
pub(crate) fn fault(what: impl Into<String>) -> WorkRegisterError {
    WorkGraphError::Store(what.into()).into()
}

/// How `actor` relates to `responsibility` for a proposal or an answer:
/// the first role it has there in the order responsible, decider,
/// consulted, informed (the role the input is recorded with, and the one
/// its readback says), `Neither` where it has none or there is no such
/// responsibility, `Unbound` where the service is bound to nobody.
pub(crate) fn relation_of(
    responsibility: Option<&WorkResponsibility>,
    actor: Option<&WorkOrderParty>,
) -> ActorRelation {
    let Some(actor) = actor else {
        return ActorRelation::Unbound;
    };
    match responsibility.and_then(|responsibility| responsibility.role_of(actor)) {
        Some(WorkRegisterRole::Responsible) => ActorRelation::Responsible,
        Some(WorkRegisterRole::Decider) => ActorRelation::Decider,
        Some(WorkRegisterRole::Consulted) => ActorRelation::Consulted,
        Some(WorkRegisterRole::Informed) => ActorRelation::Informed,
        None => ActorRelation::Neither,
    }
}

/// How `actor` relates to `responsibility` for a ruling: `Decider`
/// wherever it is the decider the host bound, whatever else it is there
/// (the right to rule is the binding's, also for a responsible party that
/// is bound as its own decider), else as for a proposal.
pub(crate) fn ruling_relation_of(
    responsibility: Option<&WorkResponsibility>,
    actor: Option<&WorkOrderParty>,
) -> ActorRelation {
    match (responsibility, actor) {
        (Some(responsibility), Some(party)) if responsibility.is_decider(party) => {
            ActorRelation::Decider
        }
        _ => relation_of(responsibility, actor),
    }
}

/// The role a relation that takes part stands for.
pub(crate) fn role_of(relation: ActorRelation) -> Option<WorkRegisterRole> {
    match relation {
        ActorRelation::Responsible => Some(WorkRegisterRole::Responsible),
        ActorRelation::Decider => Some(WorkRegisterRole::Decider),
        ActorRelation::Consulted => Some(WorkRegisterRole::Consulted),
        ActorRelation::Informed => Some(WorkRegisterRole::Informed),
        ActorRelation::Unbound | ActorRelation::Neither => None,
    }
}

/// The machine state of no record.
pub(crate) fn absent() -> RulingMachineState {
    RulingMachineState {
        lifecycle_phase: RulingPhase::Absent,
        replaced_another: false,
    }
}

/// Check the history before projecting a stored ruling, including on
/// reads. An operative row can never carry a withdrawal or replacement.
pub(crate) fn ruling_phase(ruling: &WorkRuling) -> Result<RulingPhase, WorkRegisterError> {
    Ok(
        match (
            ruling.state,
            ruling.superseded_by.is_some(),
            ruling.revocation.is_some(),
            ruling.spend.is_some(),
            ruling.deletion.is_some(),
        ) {
            (WorkRulingState::Operative, false, false, false, false) => RulingPhase::Ruled,
            (WorkRulingState::Superseded, true, false, false, false) => RulingPhase::Superseded,
            (WorkRulingState::Revoked, false, true, false, false) => RulingPhase::Revoked,
            (WorkRulingState::Spent, false, false, true, false) => RulingPhase::Spent,
            (WorkRulingState::Deleted, prior, revoked, spent, true)
                if u8::from(prior) + u8::from(revoked) + u8::from(spent) <= 1 =>
            {
                RulingPhase::Deleted
            }
            _ => return Err(fault("the ruling state disagrees with its history")),
        },
    )
}

/// The machine state of a stored proposal and the ruling on it.
///
/// A stored pair that is no state of the machine (a ruled proposal with no
/// ruling, an open one with a ruling, a ruling of another proposal) is a
/// fault: nothing is decided on it.
pub(crate) fn state_of(
    proposal: &WorkProposal,
    ruling: Option<&WorkRuling>,
) -> Result<RulingMachineState, WorkRegisterError> {
    let state = match (proposal.state, &proposal.ruling, ruling) {
        (WorkProposalState::Open, None, None) => RulingMachineState {
            lifecycle_phase: RulingPhase::Proposed,
            replaced_another: false,
        },
        (WorkProposalState::Ruled, Some(named), Some(ruling))
            if named == &ruling.id
                && ruling.proposal == proposal.id
                && ruling.responsibility == proposal.responsibility
                && ruling.scope == proposal.scope
                && ruling.affects == proposal.affects =>
        {
            RulingMachineState {
                lifecycle_phase: ruling_phase(ruling)?,
                replaced_another: ruling.supersedes.is_some(),
            }
        }
        _ => {
            return Err(fault(format!(
                "the stored proposal {} and its ruling are no state of the ruling lifecycle",
                proposal.id
            )));
        }
    };
    // The machine's own invariants have the last word on what a state is.
    kernel::WorkRulingLifecycleMachineAuthority::recover_from_state(state.clone()).map_err(
        |error| {
            fault(format!(
                "the stored proposal {} is no state of the ruling lifecycle: {error:?}",
                proposal.id
            ))
        },
    )?;
    Ok(state)
}

/// What the machine answered to one input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RulingAnswer {
    /// The record moved to this phase; `replaced` where the move is a
    /// ruling that replaces another.
    Moved { to: RulingPhase, replaced: bool },
    /// An answer is recorded; nothing moved.
    Answered,
    /// The input is refused.
    Refused(kernel::WorkRulingLifecycleRefusal),
    /// The input is no input of the lifecycle.
    Invalid(kernel::WorkRulingLifecycleInvalid),
    /// Read this, and ask again.
    Facts(FactsNeeded),
}

/// Give `input` to the machine at `state`.
pub(crate) fn apply(
    state: &RulingMachineState,
    input: RulingInput,
) -> Result<RulingAnswer, WorkRegisterError> {
    let mut authority =
        kernel::WorkRulingLifecycleMachineAuthority::recover_from_state(state.clone())
            .map_err(|error| fault(format!("no state of the ruling lifecycle: {error:?}")))?;
    let effects = kernel::WorkRulingLifecycleMachineMutator::apply(&mut authority, input)
        .map_err(|error| fault(format!("the ruling lifecycle has no arm: {error:?}")))?
        .into_effects();
    let mut moved = None;
    let mut replaced = false;
    let mut other = None;
    let mut answers = 0_usize;
    for effect in effects {
        match effect {
            kernel::WorkRulingLifecycleEffect::RulingMoved { to } => {
                moved = Some(to);
                answers += 1;
            }
            kernel::WorkRulingLifecycleEffect::ReplacedRulingSuperseded => replaced = true,
            kernel::WorkRulingLifecycleEffect::AnswerRecorded => {
                other = Some(RulingAnswer::Answered);
                answers += 1;
            }
            kernel::WorkRulingLifecycleEffect::InputRefused { reason } => {
                other = Some(RulingAnswer::Refused(reason));
                answers += 1;
            }
            kernel::WorkRulingLifecycleEffect::InputInvalid { reason } => {
                other = Some(RulingAnswer::Invalid(reason));
                answers += 1;
            }
            kernel::WorkRulingLifecycleEffect::FactsRequired { facts } => {
                other = Some(RulingAnswer::Facts(facts));
                answers += 1;
            }
        }
    }
    match (answers, moved, other) {
        (1, Some(to), None) => Ok(RulingAnswer::Moved { to, replaced }),
        (1, None, Some(answer)) if !replaced => Ok(answer),
        _ => Err(fault(
            "the ruling lifecycle answered an input with other than one typed answer",
        )),
    }
}

/// The service's refusal for the machine's. `expected` and `current` are
/// the versions the input stated, for the one refusal that names them.
pub(crate) fn refusal(
    refused: kernel::WorkRulingLifecycleRefusal,
    expected: u64,
    current: u64,
) -> WorkRegisterRefusal {
    use kernel::WorkRulingLifecycleRefusal as Refusal;
    match refused {
        Refusal::ActorRequired => WorkRegisterRefusal::ActorRequired,
        Refusal::ResponsibilityNotFound => WorkRegisterRefusal::ResponsibilityNotFound,
        Refusal::NotTheDecider => WorkRegisterRefusal::NotTheDecider,
        Refusal::StaleRegisterVersion => {
            WorkRegisterRefusal::StaleRegisterVersion { expected, current }
        }
        Refusal::ProposalNotFound => WorkRegisterRefusal::ProposalNotFound,
        Refusal::ProposalNotOpen => WorkRegisterRefusal::ProposalNotOpen,
        Refusal::OutsideDeciderScope => WorkRegisterRefusal::OutsideDeciderScope,
        Refusal::WorkNotUnderResponsibility => WorkRegisterRefusal::WorkNotUnderResponsibility,
        Refusal::RulingNotOperative => WorkRegisterRefusal::RulingNotOperative,
        Refusal::AuthorityNotLive => WorkRegisterRefusal::AuthorityNotLive,
        Refusal::AuthorityNotKnown => WorkRegisterRefusal::AuthorityNotKnown,
        Refusal::ReplacementTooNarrow => WorkRegisterRefusal::ReplacementTooNarrow,
    }
}

/// The host's answer about a grant, as the machine's raw fact.
pub(crate) fn grant_fact(answer: &WorkDecisionGrantAnswer) -> GrantAnswer {
    match answer {
        WorkDecisionGrantAnswer::Granted(_) => GrantAnswer::Granted,
        WorkDecisionGrantAnswer::NotGranted => GrantAnswer::NotGranted,
        WorkDecisionGrantAnswer::NotKnown => GrantAnswer::NotKnown,
    }
}

/// An answer the service has no use for at this point: a fault of the
/// service against the machine.
pub(crate) fn unexpected(answer: RulingAnswer, at: &str) -> WorkRegisterError {
    fault(format!(
        "the ruling lifecycle answered {answer:?} at {at}, which the register service cannot carry out"
    ))
}

// ---------------------------------------------------------------------
// The responsibility's own lifecycle: `WorkResponsibilityLifecycleMachine`.
// ---------------------------------------------------------------------

use crate::machines::work_responsibility_lifecycle as responsibility_kernel;
use crate::order::WorkOrderDesignation;

pub(crate) use responsibility_kernel::{
    WorkResponsibilityActorRelation as HolderRelation,
    WorkResponsibilityFactsNeeded as ResponsibilityFacts,
    WorkResponsibilityGrantAnswer as BindingGrant,
    WorkResponsibilityLifecycleInput as ResponsibilityInput,
    WorkResponsibilityLifecycleMachineState as ResponsibilityMachineState,
    WorkResponsibilityLifecyclePhase as ResponsibilityPhase,
    WorkResponsibilityPartyKind as PartyKind, WorkResponsibilitySeatAnswer as SeatFact,
    WorkResponsibilityStandingAnswer as StandingFact,
    WorkResponsibilitySuccessionAnswer as SuccessionFact,
    WorkResponsibilitySuccessionUse as SuccessionUseFact,
};

/// How `actor` relates to `responsibility` for an input on the
/// responsibility itself: its responsible party, a party that takes part
/// otherwise, or neither.
pub(crate) fn holder_relation_of(
    responsibility: Option<&WorkResponsibility>,
    actor: Option<&WorkOrderParty>,
) -> HolderRelation {
    let Some(actor) = actor else {
        return HolderRelation::Unbound;
    };
    match responsibility.and_then(|responsibility| responsibility.role_of(actor)) {
        Some(WorkRegisterRole::Responsible) => HolderRelation::Responsible,
        Some(_) => HolderRelation::Participant,
        None => HolderRelation::Neither,
    }
}

/// The kind of a pinned party.
pub(crate) fn kind_of_party(party: &WorkOrderParty) -> PartyKind {
    match (party.owner_key(), party.seat()) {
        (None, _) => PartyKind::Counterpart,
        (Some(_), Some(_)) => PartyKind::Member,
        (Some(_), None) => PartyKind::Principal,
    }
}

/// The kind of the party a request designates.
pub(crate) fn kind_of_designation(designation: &WorkOrderDesignation) -> PartyKind {
    match designation {
        WorkOrderDesignation::Local { key } if key.as_mob_agent().is_some() => PartyKind::Member,
        WorkOrderDesignation::Local { .. } => PartyKind::Principal,
        _ => PartyKind::Counterpart,
    }
}

/// The machine state of no responsibility.
pub(crate) fn no_responsibility() -> ResponsibilityMachineState {
    ResponsibilityMachineState {
        lifecycle_phase: ResponsibilityPhase::Absent,
        version: 0,
        decider_bound: false,
        delegated: false,
    }
}

/// The machine state of a stored responsibility. A stored record that is
/// no state of the machine is a fault: nothing is decided on it.
pub(crate) fn responsibility_state_of(
    responsibility: &WorkResponsibility,
) -> Result<ResponsibilityMachineState, WorkRegisterError> {
    let state = ResponsibilityMachineState {
        lifecycle_phase: match responsibility.state {
            crate::register::WorkResponsibilityState::Held => ResponsibilityPhase::Held,
        },
        version: responsibility.version,
        decider_bound: responsibility.decider.is_some(),
        delegated: responsibility.parent.is_some(),
    };
    responsibility_kernel::WorkResponsibilityLifecycleMachineAuthority::recover_from_state(
        state.clone(),
    )
    .map_err(|error| {
        fault(format!(
            "the stored responsibility {} is no state of the responsibility lifecycle: {error:?}",
            responsibility.id
        ))
    })?;
    Ok(state)
}

/// The machine state of the responsibility that stands for a piece of
/// work, or of none.
pub(crate) fn standing_state_of(
    responsibility: Option<&WorkResponsibility>,
) -> Result<ResponsibilityMachineState, WorkRegisterError> {
    responsibility.map_or_else(|| Ok(no_responsibility()), responsibility_state_of)
}

/// What a move of a responsibility carries beside its new version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Carried {
    Nothing,
    DelegatedChild,
    Participant,
    Decider,
    TakeOver,
}

/// What the responsibility machine answered to one input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResponsibilityAnswer {
    /// The record moved and stands at this version.
    Moved { version: u64, carries: Carried },
    /// The input is refused.
    Refused(responsibility_kernel::WorkResponsibilityLifecycleRefusal),
    /// The input is no input of the lifecycle.
    Invalid(responsibility_kernel::WorkResponsibilityLifecycleInvalid),
    /// Read this, and ask again.
    Facts(ResponsibilityFacts),
}

/// Give `input` to the responsibility machine at `state`.
pub(crate) fn apply_responsibility(
    state: &ResponsibilityMachineState,
    input: ResponsibilityInput,
) -> Result<ResponsibilityAnswer, WorkRegisterError> {
    use responsibility_kernel::WorkResponsibilityLifecycleEffect as Effect;
    let mut authority =
        responsibility_kernel::WorkResponsibilityLifecycleMachineAuthority::recover_from_state(
            state.clone(),
        )
        .map_err(|error| {
            fault(format!(
                "no state of the responsibility lifecycle: {error:?}"
            ))
        })?;
    let effects = responsibility_kernel::WorkResponsibilityLifecycleMachineMutator::apply(
        &mut authority,
        input,
    )
    .map_err(|error| {
        fault(format!(
            "the responsibility lifecycle has no arm: {error:?}"
        ))
    })?
    .into_effects();
    let mut moved = None;
    let mut carried = Vec::new();
    let mut others = Vec::new();
    for effect in effects {
        match effect {
            Effect::ResponsibilityMoved { version } => {
                if moved.replace(version).is_some() {
                    return Err(fault(
                        "the responsibility lifecycle moved twice at one input",
                    ));
                }
            }
            Effect::DelegatedChildOpened => carried.push(Carried::DelegatedChild),
            Effect::ParticipantNamed => carried.push(Carried::Participant),
            Effect::DeciderBound => carried.push(Carried::Decider),
            Effect::ResponsibilityTakenOver => carried.push(Carried::TakeOver),
            Effect::InputRefused { reason } => others.push(ResponsibilityAnswer::Refused(reason)),
            Effect::InputInvalid { reason } => others.push(ResponsibilityAnswer::Invalid(reason)),
            Effect::FactsRequired { facts } => others.push(ResponsibilityAnswer::Facts(facts)),
        }
    }
    match (moved, carried.as_slice(), others.as_slice()) {
        (Some(version), [], []) => Ok(ResponsibilityAnswer::Moved {
            version,
            carries: Carried::Nothing,
        }),
        (Some(version), [carries], []) => Ok(ResponsibilityAnswer::Moved {
            version,
            carries: *carries,
        }),
        (None, [], [answer]) => Ok(*answer),
        _ => Err(fault(
            "the responsibility lifecycle answered an input with other than one typed answer",
        )),
    }
}

/// The version a committed step of a proposal gives its responsibility:
/// the machine's, never the service's own count.
pub(crate) fn version_after_proposal_step(
    responsibility: &WorkResponsibility,
) -> Result<u64, WorkRegisterError> {
    match apply_responsibility(
        &responsibility_state_of(responsibility)?,
        ResponsibilityInput::RecordProposalStep,
    )? {
        ResponsibilityAnswer::Moved {
            version,
            carries: Carried::Nothing,
        } => Ok(version),
        other => Err(fault(format!(
            "the responsibility lifecycle answered {other:?} to a committed proposal step"
        ))),
    }
}

/// The service's refusal for the responsibility machine's. `expected` and
/// `current` are the versions of the input, for the one refusal that names
/// them.
pub(crate) fn responsibility_refusal(
    refused: responsibility_kernel::WorkResponsibilityLifecycleRefusal,
    expected: u64,
    current: u64,
) -> WorkRegisterRefusal {
    use responsibility_kernel::WorkResponsibilityLifecycleRefusal as Refusal;
    match refused {
        Refusal::ActorRequired => WorkRegisterRefusal::ActorRequired,
        Refusal::ResponsibilityNotFound => WorkRegisterRefusal::ResponsibilityNotFound,
        Refusal::ResponsibilityExists => WorkRegisterRefusal::ResponsibilityExists,
        Refusal::WorkNotHeld => WorkRegisterRefusal::WorkNotHeld,
        Refusal::NotAChild => WorkRegisterRefusal::NotAChild,
        Refusal::NotResponsible => WorkRegisterRefusal::NotResponsible,
        Refusal::ParticipantNotSeated => WorkRegisterRefusal::ParticipantNotSeated,
        Refusal::ParticipantExists => WorkRegisterRefusal::ParticipantExists,
        Refusal::StaleRegisterVersion => {
            WorkRegisterRefusal::StaleRegisterVersion { expected, current }
        }
        Refusal::NotTheSuccessor => WorkRegisterRefusal::NotTheSuccessor,
        Refusal::AuthorityNotLive => WorkRegisterRefusal::AuthorityNotLive,
        Refusal::AuthorityNotKnown => WorkRegisterRefusal::AuthorityNotKnown,
    }
}

/// The service's answer where an input is no input of a responsibility's
/// lifecycle.
pub(crate) fn responsibility_invalid(
    reason: responsibility_kernel::WorkResponsibilityLifecycleInvalid,
) -> WorkRegisterError {
    use responsibility_kernel::WorkResponsibilityLifecycleInvalid as Invalid;
    match reason {
        Invalid::PartyOfAnotherGraph => WorkGraphError::InvalidInput(
            "a party of the register is an owner of this graph".to_string(),
        )
        .into(),
        Invalid::NoResponsibilityToAdvance => {
            fault("a step of a proposal was reported for a responsibility that does not stand")
        }
    }
}

/// What the service does with a responsibility answer it cannot carry out
/// at this point: the typed refusal, the invalid input, or a fault.
pub(crate) fn responsibility_stop(
    answer: ResponsibilityAnswer,
    expected: u64,
    current: u64,
    at: &str,
) -> WorkRegisterError {
    match answer {
        ResponsibilityAnswer::Refused(refused) => {
            responsibility_refusal(refused, expected, current).into()
        }
        ResponsibilityAnswer::Invalid(reason) => responsibility_invalid(reason),
        other => fault(format!(
            "the responsibility lifecycle answered {other:?} at {at}, which the register service cannot carry out"
        )),
    }
}
