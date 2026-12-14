//! Which outcome a normalized request gets under the approval rules.
//!
//! A rule governs a change when the change is of one of its classes, its
//! requester selector selects the requester (by kind, host surface, agent
//! identity, profile and authority labels), and its target selector selects
//! the identity the change is of, by name, profile and authority labels.
//! Who created that identity is never read. A create is of each identity it
//! names; an update is of its identity both as it is and as the update
//! leaves it, so a rule for either governs it; a removal is of its identity
//! as it is. Every rule that governs a change of the request applies, and
//! the strictest outcome wins; a change no rule governs gets the default
//! (deny unless the host says otherwise).
//!
//! Equally strict outcomes that hold a decision name one approver, and a
//! review one reviewer: when they name different ones, no one approver may
//! decide the whole request, and it is refused `approval_unavailable`
//! before anything is held, so the requester splits it. Otherwise the first
//! of them, in change class order, then target order, then declaration
//! order, gives the plan's change and timeout, and a notice's approver.
//!
//! A peer that needs approval raises the outcome to a human decision. A
//! raised outcome keeps the deciding rules' approver; when they name none,
//! nobody can decide and the request is refused `approval_unavailable`
//! before anything is held. Authority fields need a human decision and are
//! refused under any other outcome. Only setting one does: an update that
//! removes authority fields narrows the identity's authority, and gets its
//! change classes' outcome like any other narrowing.
//!
//! A change of an agent's tools is no change class, and nothing above
//! governs it. It has rules of its own (`approval.tools`): each governs by
//! its two selectors alone, the strictest outcome among them wins, and
//! where none governs the change it is refused
//! ([`IdentityRefusalKind::ToolsChangeDenied`]); the default outcome is
//! never read for it, so a host that never ruled on it does not open it by
//! a permissive default or by a rule it wrote for something else. A
//! request that changes tools and touches change classes too gets the
//! stricter of what the two give, and its plan names the class as it does
//! without the tools ([`plan_approval_with_tools`]); a request that changes
//! tools alone touches no class and has a plan of its own type
//! ([`ToolsApprovalPlan`], [`plan_tools_approval`]).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use super::config::{ApprovalKind, ChangeClass};
use super::policy::{ApprovalPolicy, ApprovalRule, ApproverRule, OutcomeRule};
use super::refusal::{IdentityRefusal, IdentityRefusalKind, RequestProblem};
use super::request::RequesterFacts;

const APPROVER_ID_MAX_BYTES: usize = 256;

/// The outcome a request gets, with who decides.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlannedOutcome {
    /// Commits at once.
    Allow,
    /// Commits at once; the approver is notified.
    Notify {
        /// Who is notified.
        approver_id: String,
    },
    /// The reviewer decides, and may escalate to the approver.
    Review {
        /// Who decides an escalation.
        approver_id: String,
        /// The reviewer identity.
        reviewer: String,
        /// Review rounds.
        max_rounds: u64,
    },
    /// An authenticated human acting for the approver decides.
    RequireApproval {
        /// Who decides.
        approver_id: String,
    },
}

/// The approval plan of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApprovalPlan {
    /// The outcome.
    pub outcome: PlannedOutcome,
    /// The change class whose rule decided.
    pub change: ChangeClass,
    /// The decision's timeout, in milliseconds.
    pub timeout_ms: u64,
    /// Whether the outcome was raised to a human decision.
    pub raised: bool,
}

impl ApprovalPlan {
    /// The outcome's kind.
    pub fn kind(&self) -> ApprovalKind {
        match self.outcome {
            PlannedOutcome::Allow => ApprovalKind::Allow,
            PlannedOutcome::Notify { .. } => ApprovalKind::Notify,
            PlannedOutcome::Review { .. } => ApprovalKind::Review,
            PlannedOutcome::RequireApproval { .. } => ApprovalKind::RequireApproval,
        }
    }

    /// Whether the request is held for a decision before it commits.
    pub fn holds_decision(&self) -> bool {
        matches!(
            self.outcome,
            PlannedOutcome::Review { .. } | PlannedOutcome::RequireApproval { .. }
        )
    }
}

/// An identity a request changes, as the approval rules select it: its
/// name, its profile and its authority labels.
#[derive(Debug, Clone, Copy)]
pub struct PlanTarget<'a> {
    /// The identity.
    pub identity: &'a str,
    /// Its profile.
    pub profile: &'a str,
    /// Its authority labels.
    pub authority_labels: &'a BTreeMap<String, String>,
}

/// What the approval rules are asked about a request.
#[derive(Debug, Clone, Copy)]
pub struct PlanRequest<'a> {
    /// The change classes the request touches.
    pub classes: &'a BTreeSet<ChangeClass>,
    /// The identities the request changes, as the rules select them.
    pub targets: &'a [PlanTarget<'a>],
    /// Whether the request needs at least a human decision.
    pub raise: bool,
    /// An authority field the request sets, if any. Removing authority
    /// fields sets none: it narrows, and needs no human decision of its
    /// own.
    pub authority_field: Option<&'a str>,
}

/// The approval plan of a request that changes an agent's tools and touches
/// no change class: what the rules for a change of tools
/// (`approval.tools`) give it. It names no change class: none decided.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolsApprovalPlan {
    /// The outcome.
    pub outcome: PlannedOutcome,
    /// The decision's timeout, in milliseconds.
    pub timeout_ms: u64,
}

impl ToolsApprovalPlan {
    /// The outcome's kind.
    pub fn kind(&self) -> ApprovalKind {
        kind_of(&self.outcome)
    }

    /// Whether the request is held for a decision before it commits.
    pub fn holds_decision(&self) -> bool {
        holds_decision(&self.outcome)
    }
}

/// The kind of a planned outcome.
fn kind_of(outcome: &PlannedOutcome) -> ApprovalKind {
    match outcome {
        PlannedOutcome::Allow => ApprovalKind::Allow,
        PlannedOutcome::Notify { .. } => ApprovalKind::Notify,
        PlannedOutcome::Review { .. } => ApprovalKind::Review,
        PlannedOutcome::RequireApproval { .. } => ApprovalKind::RequireApproval,
    }
}

/// Whether a planned outcome holds its request for a decision.
fn holds_decision(outcome: &PlannedOutcome) -> bool {
    matches!(
        outcome,
        PlannedOutcome::Review { .. } | PlannedOutcome::RequireApproval { .. }
    )
}

/// Which of a request's targets its change of tools is asked for. The rule
/// all three follow: what an identity HOLDS as the request leaves it must
/// be admitted there, and what it holds now may be changed by one who is
/// admitted a change of it as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolsTargets {
    /// Every target: a request that names a set of tool overrides, for the
    /// identity as it is and as the request leaves it (a create's
    /// identities, each as the create makes it).
    Every,
    /// The identity as the request leaves it alone, the last target: a set
    /// the request does not change but carries onto it. An update that
    /// moves an identity, or changes its authority labels, while its record
    /// holds tool overrides carries them.
    AsItLeaves,
    /// The identity as it is alone, the first target: a change that leaves
    /// the identity holding no overrides. An update that returns an
    /// identity to its profile in every family is one: as it leaves, it
    /// holds nothing a rule would have to admit.
    AsItIs,
}

impl ToolsTargets {
    /// The targets of `targets` the change of tools is asked for.
    pub(crate) fn of<'t, 'a>(self, targets: &'t [PlanTarget<'a>]) -> &'t [PlanTarget<'a>] {
        match self {
            Self::Every => targets,
            Self::AsItLeaves => &targets[targets.len().saturating_sub(1)..],
            Self::AsItIs => &targets[..targets.len().min(1)],
        }
    }
}

/// What an outcome among the strictest was given for: a change class of
/// the request, or its change of tools, which no class names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// A change class.
    Class(ChangeClass),
    /// The change of tools.
    Tools,
}

/// Who gave an outcome among the strictest: a rule that governs the change,
/// or the default, which answers a change that no rule governs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Given {
    /// A rule that governs the change.
    ByRule,
    /// The default outcome: no rule governed the change.
    ByDefault,
}

/// One of the strictest outcomes of a request: the outcome, what it was
/// given for, and who gave it.
type Tied<'a> = (&'a OutcomeRule, Asked, Given);

/// A request the rules refuse: the refusal its caller is answered, and
/// whether the default outcome was what denied it. The refusal is boxed:
/// this is the error of the planner's own functions, and a refusal with a
/// flag beside it would make each of their results a large one.
#[derive(Debug)]
pub(crate) struct PlanRefused {
    /// The refusal.
    pub(crate) refusal: Box<IdentityRefusal>,
    /// Whether the outcome that denied the request was the default's: no
    /// rule governed the change it answered. `false` where a rule denied
    /// it, and for every refusal that is no denial.
    pub(crate) denied_by_default: bool,
}

impl From<IdentityRefusal> for PlanRefused {
    /// A refusal that is no denial by the default outcome.
    fn from(refusal: IdentityRefusal) -> Self {
        Self {
            refusal: Box::new(refusal),
            denied_by_default: false,
        }
    }
}

/// What the rules give a request: the outcome, what it was given for, and
/// what the rules for a change of tools gave by themselves where they were
/// asked.
struct Planned {
    outcome: PlannedOutcome,
    decided: Asked,
    /// The first change class among the strictest outcomes of the classes
    /// alone: the class a plan names. `None` for a request that touches no
    /// class.
    class: Option<ChangeClass>,
    /// The strictest outcome the rules for a change of tools gave, where
    /// the request changes tools.
    tools: Option<ApprovalKind>,
    timeout_ms: u64,
    raised: bool,
}

/// The approval plan of a request by `requester`.
pub fn plan_approval(
    policy: &ApprovalPolicy,
    requester: &RequesterFacts,
    request: &PlanRequest<'_>,
) -> Result<ApprovalPlan, IdentityRefusal> {
    plan_approval_told(policy, requester, request).map_err(|refused| *refused.refusal)
}

/// [`plan_approval`], which says of a request the rules deny whether the
/// default outcome denied it or a rule did ([`PlanRefused`]). The plan and
/// the refusal are the ones [`plan_approval`] answers.
pub(crate) fn plan_approval_told(
    policy: &ApprovalPolicy,
    requester: &RequesterFacts,
    request: &PlanRequest<'_>,
) -> Result<ApprovalPlan, PlanRefused> {
    let planned = plan_told(policy, requester, request, None)?;
    let Asked::Class(change) = planned.decided else {
        // No change of tools was asked, so a class decided.
        return Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Empty,
        })
        .into());
    };
    Ok(ApprovalPlan {
        outcome: planned.outcome,
        change,
        timeout_ms: planned.timeout_ms,
        raised: planned.raised,
    })
}

/// [`plan_approval`] of a request that touches change classes and changes
/// tools too, of the identities `tools` (the ones of the request whose
/// tools it changes, as the rules select them): the stricter of what the
/// rules for its classes and the rules for a change of tools give. The
/// plan names the change class as [`plan_approval`] names it without the
/// tools: the first class among the strictest outcomes of the classes.
/// Beside the plan, the strictest outcome the rules for a change of tools
/// gave by themselves. A change of tools no such rule governs refuses the
/// whole request ([`IdentityRefusalKind::ToolsChangeDenied`]).
pub(crate) fn plan_approval_with_tools(
    policy: &ApprovalPolicy,
    requester: &RequesterFacts,
    request: &PlanRequest<'_>,
    tools: &[PlanTarget<'_>],
) -> Result<(ApprovalPlan, ApprovalKind), IdentityRefusal> {
    let planned = plan(policy, requester, request, Some(tools))?;
    let (Some(change), Some(tools)) = (planned.class, planned.tools) else {
        // A request that touches no class, or names no identity whose
        // tools it changes, has no plan of this type.
        return Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Empty,
        }));
    };
    Ok((
        ApprovalPlan {
            outcome: planned.outcome,
            change,
            timeout_ms: planned.timeout_ms,
            raised: planned.raised,
        },
        tools,
    ))
}

/// The plan of a request that changes the tools of the identities `tools`
/// (as the rules select them) and touches no change class: what the rules
/// for a change of tools give it. Where none governs it, it is refused
/// ([`IdentityRefusalKind::ToolsChangeDenied`]).
pub(crate) fn plan_tools_approval(
    policy: &ApprovalPolicy,
    requester: &RequesterFacts,
    tools: &[PlanTarget<'_>],
) -> Result<ToolsApprovalPlan, IdentityRefusal> {
    let no_classes = BTreeSet::new();
    let planned = plan(
        policy,
        requester,
        &PlanRequest {
            classes: &no_classes,
            targets: &[],
            raise: false,
            authority_field: None,
        },
        Some(tools),
    )?;
    Ok(ToolsApprovalPlan {
        outcome: planned.outcome,
        timeout_ms: planned.timeout_ms,
    })
}

/// What the rules give `request`, asked by `requester`, and its change of
/// tools where it has one: `tools` holds the identities whose tools it
/// changes, as the rules select them.
fn plan(
    policy: &ApprovalPolicy,
    requester: &RequesterFacts,
    request: &PlanRequest<'_>,
    tools: Option<&[PlanTarget<'_>]>,
) -> Result<Planned, IdentityRefusal> {
    plan_told(policy, requester, request, tools).map_err(|refused| *refused.refusal)
}

/// [`plan`], which says of a request the rules deny whether the default
/// outcome denied it or a rule did ([`PlanRefused`]).
fn plan_told(
    policy: &ApprovalPolicy,
    requester: &RequesterFacts,
    request: &PlanRequest<'_>,
    tools: Option<&[PlanTarget<'_>]>,
) -> Result<Planned, PlanRefused> {
    // The strictest outcomes over every change of every target, in change
    // class order, then target order, then declaration order.
    //
    // Under a policy as a mob beside the launch mob applies it, a rule
    // that names agents only tightens. For each change of each target the
    // rules that name no agent give an outcome first: the strictest of
    // them, and the default when none governs, so a rule that selects by a
    // name never stands in for the default. A rule that names agents takes
    // part there only when its outcome is strictly stricter than that. One
    // that is as strict takes no part: beside an equally strict rule that
    // names no agent it would choose the approver, the time limit or, by
    // stating another approver, the refusal, and none of these is a name's
    // to choose in such a mob. The outcomes of the rules by name that take
    // part are kept apart and join the others last: the equally strict
    // outcomes are the whole request's, so a rule by name that tightened
    // one change may equal a rule that names no agent of another change,
    // and among such equals the one from the rule that names no agent goes
    // first (the first of the equals gives the decision its time limit).
    let names_only_tighten = policy.names_agents_only_to_tighten();
    let names_no_agent = |rule: &ApprovalRule| !(names_only_tighten && rule.names_agents());
    let mut tied: Vec<Tied<'_>> = Vec::new();
    let mut tied_by_name: Vec<Tied<'_>> = Vec::new();
    for change in request.classes {
        for target in request.targets {
            let governing: Vec<&ApprovalRule> = policy
                .rules()
                .iter()
                .filter(|rule| {
                    rule.governs(
                        *change,
                        requester,
                        target.identity,
                        target.profile,
                        target.authority_labels,
                    )
                })
                .collect();
            let without_a_name = governing
                .iter()
                .filter(|rule| names_no_agent(rule))
                .map(|rule| rule.outcome().kind())
                .max();
            if without_a_name.is_none() {
                keep_strictest(
                    &mut tied,
                    policy.default_outcome(),
                    Asked::Class(*change),
                    Given::ByDefault,
                );
            }
            let without_a_name = without_a_name.unwrap_or_else(|| policy.default_outcome().kind());
            for rule in governing {
                if names_no_agent(rule) {
                    keep_strictest(
                        &mut tied,
                        rule.outcome(),
                        Asked::Class(*change),
                        Given::ByRule,
                    );
                } else if rule.outcome().kind() > without_a_name {
                    keep_strictest(
                        &mut tied_by_name,
                        rule.outcome(),
                        Asked::Class(*change),
                        Given::ByRule,
                    );
                }
            }
        }
    }
    for (outcome, asked, given) in tied_by_name {
        keep_strictest(&mut tied, outcome, asked, given);
    }
    // The class a plan names: the first among the strictest outcomes of
    // the classes alone, as it is for a request that changes no tools.
    let class = tied.first().and_then(|(_, asked, _)| match asked {
        Asked::Class(change) => Some(*change),
        Asked::Tools => None,
    });
    // The change of tools, after every class: its own rules alone govern
    // it, and where none that names no agent governs it for a target it is
    // refused, whatever the default outcome is. A rule by name that only
    // tightens tightens nothing there.
    let mut tools_kind = None;
    if let Some(tools) = tools {
        let mut tied_tools: Vec<Tied<'_>> = Vec::new();
        let mut tied_tools_by_name: Vec<Tied<'_>> = Vec::new();
        for target in tools {
            let governing: Vec<&ApprovalRule> = policy
                .tools_rules()
                .iter()
                .filter(|rule| {
                    rule.selects(
                        requester,
                        target.identity,
                        target.profile,
                        target.authority_labels,
                    )
                })
                .collect();
            let Some(without_a_name) = governing
                .iter()
                .filter(|rule| names_no_agent(rule))
                .map(|rule| rule.outcome().kind())
                .max()
            else {
                return Err(IdentityRefusal::new(IdentityRefusalKind::ToolsChangeDenied).into());
            };
            for rule in governing {
                if names_no_agent(rule) {
                    keep_strictest(&mut tied_tools, rule.outcome(), Asked::Tools, Given::ByRule);
                } else if rule.outcome().kind() > without_a_name {
                    keep_strictest(
                        &mut tied_tools_by_name,
                        rule.outcome(),
                        Asked::Tools,
                        Given::ByRule,
                    );
                }
            }
        }
        for (outcome, asked, given) in tied_tools_by_name {
            keep_strictest(&mut tied_tools, outcome, asked, given);
        }
        tools_kind = tied_tools.first().map(|(outcome, _, _)| outcome.kind());
        for (outcome, asked, given) in tied_tools {
            keep_strictest(&mut tied, outcome, asked, given);
        }
    }
    let Some(&(rule, decided, given)) = tied.first() else {
        return Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Empty,
        })
        .into());
    };
    // A denial says who gave it: the default, where no rule governed the
    // change that the first of the strictest outcomes answers, or a rule.
    let denied = || PlanRefused {
        refusal: Box::new(match decided {
            Asked::Class(change) => {
                IdentityRefusal::new(IdentityRefusalKind::ChangeDenied { change })
            }
            Asked::Tools => IdentityRefusal::new(IdentityRefusalKind::ToolsChangeDenied),
        }),
        denied_by_default: given == Given::ByDefault,
    };
    if rule.kind() == ApprovalKind::Deny {
        return Err(denied());
    }
    let raised = request.raise && rule.kind() < ApprovalKind::RequireApproval;
    let outcome_kind = if raised {
        ApprovalKind::RequireApproval
    } else {
        rule.kind()
    };
    if outcome_kind != ApprovalKind::RequireApproval
        && let Some(key) = request.authority_field
    {
        return Err(
            IdentityRefusal::new(IdentityRefusalKind::AuthorityFieldNeedsApproval {
                key: key.to_owned(),
            })
            .into(),
        );
    }
    let labels = &requester.authority_labels;
    let outcome = match outcome_kind {
        ApprovalKind::Allow => PlannedOutcome::Allow,
        ApprovalKind::Notify => PlannedOutcome::Notify {
            approver_id: approver_id(rule.approver(), labels)?,
        },
        ApprovalKind::Review => PlannedOutcome::Review {
            approver_id: one_approver(&tied, labels)?,
            reviewer: one_reviewer(&tied, requester)?,
            max_rounds: rule.max_rounds(),
        },
        ApprovalKind::RequireApproval => PlannedOutcome::RequireApproval {
            approver_id: one_approver(&tied, labels)?,
        },
        ApprovalKind::Deny => return Err(denied()),
    };
    Ok(Planned {
        outcome,
        decided,
        class,
        tools: tools_kind,
        timeout_ms: rule.timeout_ms().unwrap_or_else(|| match decided {
            Asked::Class(change) => policy.timeouts().of(change),
            Asked::Tools => policy.tools_timeout_ms(),
        }),
        raised,
    })
}

/// Keep `outcome`, given for `asked` by `given`, among the strictest
/// outcomes `tied`: a stricter one replaces them, and an equally strict one
/// joins them.
fn keep_strictest<'a>(
    tied: &mut Vec<Tied<'a>>,
    outcome: &'a OutcomeRule,
    asked: Asked,
    given: Given,
) {
    match tied
        .first()
        .map(|(current, _, _)| outcome.kind().cmp(&current.kind()))
    {
        Some(Ordering::Less) => {}
        Some(Ordering::Equal) => tied.push((outcome, asked, given)),
        Some(Ordering::Greater) | None => {
            tied.clear();
            tied.push((outcome, asked, given));
        }
    }
}

fn unavailable() -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::ApprovalUnavailable)
}

/// The one approver the equally strict outcomes `tied` name, from the
/// requesting agent's authority `labels` for a label approver:
/// `approval_unavailable` when one names none, or when they name different
/// approvers, since no one approver may then decide the whole request.
fn one_approver(
    tied: &[Tied<'_>],
    labels: &BTreeMap<String, String>,
) -> Result<String, IdentityRefusal> {
    let mut chosen: Option<String> = None;
    for (rule, _, _) in tied {
        let approver = approver_id(rule.approver(), labels)?;
        if chosen.as_ref().is_some_and(|current| *current != approver) {
            return Err(unavailable());
        }
        chosen = Some(approver);
    }
    chosen.ok_or_else(unavailable)
}

/// The one reviewer the equally strict reviews `tied` name, who is not the
/// requester: `approval_unavailable` when one names none or the requester,
/// or when they name different reviewers.
fn one_reviewer(tied: &[Tied<'_>], requester: &RequesterFacts) -> Result<String, IdentityRefusal> {
    let requester_identity = requester.requester.agent_identity();
    let mut chosen: Option<&str> = None;
    for (rule, _, _) in tied {
        let reviewer = rule
            .reviewer()
            .filter(|reviewer| Some(*reviewer) != requester_identity)
            .ok_or_else(unavailable)?;
        if chosen.is_some_and(|current| current != reviewer) {
            return Err(unavailable());
        }
        chosen = Some(reviewer);
    }
    chosen.map(str::to_owned).ok_or_else(unavailable)
}

/// The approver id an outcome names, from the requesting agent's authority
/// `labels` for a label approver, or `approval_unavailable` when it names
/// none.
fn approver_id(
    rule: Option<&ApproverRule>,
    labels: &BTreeMap<String, String>,
) -> Result<String, IdentityRefusal> {
    let id = match rule {
        Some(ApproverRule::Id(id)) => Some(id.clone()),
        Some(ApproverRule::Label(key)) => labels.get(key).cloned(),
        None => None,
    };
    id.filter(|id| is_approver_id(id)).ok_or_else(unavailable)
}

/// The decision owner's approver id rule: not empty, at most 256 bytes, no
/// control character or whitespace.
fn is_approver_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= APPROVER_ID_MAX_BYTES
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}
