//! The agent-facing tools of the responsibility register.
//!
//! The thirteen register tools run beside the item and work order tools.
//! A party opens the responsibility for work it holds, delegates child
//! work, names consulted and informed participants, records the decider the host
//! grants, proposes, answers, rules, takes a responsibility over, reads
//! what stands, and can revoke, spend or delete its own rulings. Each
//! tool calls the [`WorkRegisterService`] the host supplied.
//!
//! - **The acting party is never an argument.** Every call acts as the
//!   [`WorkActor`](crate::WorkActor) the host bound on that service
//!   ([`WorkRegisterService::bound_to`]). No input shape of this module has
//!   a field for it and every one refuses a field it does not know, so an
//!   agent can neither name itself nor act as another. A service the host
//!   bound to nobody answers every tool with the service's own
//!   [`WorkRegisterRefusal::ActorRequired`].
//! - **No right comes from an argument.** A tool names parties by
//!   designation and a scope by its topics. Who is seated, who holds a
//!   decision grant and who succeeds whom are the host's answers, asked by
//!   the service and held across the commit.
//! - **A refusal stays the service's value.** [`WorkRegisterToolError::Refused`]
//!   carries the typed [`WorkRegisterRefusal`] unchanged; its text and its
//!   code are the refusal's own and nothing is added to either.
//! - **A read is the reader's.** `read` answers a [`WorkRegisterReadback`]
//!   to a party that takes part and "no such responsibility" to everybody
//!   else; `succession` answers what a take-over must name, and nothing
//!   else, to the member the host seated.
//! - **Nothing is built before a call.** The catalog below is static text.
//!   The register service, its store and the host's answers are reached
//!   only when a tool is called, through the service the surface was given.
//! - **Offered only where the host asked.** A
//!   [`WorkGraphToolSurface`](crate::WorkGraphToolSurface) lists and serves
//!   these tools only after
//!   [`with_register_tools`](crate::WorkGraphToolSurface::with_register_tools),
//!   and never under an attention projection.

use meerkat_core::error::ToolError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use strum::IntoEnumIterator;

use super::{
    WorkGraphToolError, WorkGraphToolErrorCode, map_error, object, owner_key_schema, parse, tool,
};
use crate::order::WorkOrderDesignation;
use crate::register::{
    WorkDecisionInterpretation, WorkDecisionScope, WorkDecisionTopic, WorkParticipantRole,
    WorkProposalId, WorkRegisterError, WorkRegisterInput, WorkRegisterRefusal, WorkRegisterRequest,
    WorkResponsibilityId, WorkRulingException, WorkRulingId, WorkVerdict,
};
use crate::register_service::WorkRegisterService;
use crate::types::{WorkAdmissionKey, WorkItemId};

/// Closed catalog of the register tools.
///
/// As for [`WorkGraphToolContract`](crate::WorkGraphToolContract), the
/// variant list IS the catalog: the advertised list, the names and the
/// dispatch all iterate it, and the compiler holds each `match` to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::EnumIter)]
pub enum WorkRegisterToolContract {
    Open,
    Delegate,
    Name,
    BindDecider,
    Propose,
    Answer,
    Rule,
    TakeOver,
    Succession,
    Read,
    Revoke,
    Spend,
    Delete,
}

impl WorkRegisterToolContract {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "workgraph_register_open",
            Self::Delegate => "workgraph_register_delegate",
            Self::Name => "workgraph_register_name",
            Self::BindDecider => "workgraph_register_bind_decider",
            Self::Propose => "workgraph_register_propose",
            Self::Answer => "workgraph_register_answer",
            Self::Rule => "workgraph_register_rule",
            Self::TakeOver => "workgraph_register_take_over",
            Self::Succession => "workgraph_register_succession",
            Self::Read => "workgraph_register_read",
            Self::Revoke => "workgraph_register_revoke",
            Self::Spend => "workgraph_register_spend",
            Self::Delete => "workgraph_register_delete",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Open => {
                "Open the responsibility for a work item you hold: you become the party that answers for it. One responsibility stands for a piece of work at a time. You are the responsible party: no argument names it. `input_key` is a key you choose for this input. Retrying a recorded key writes nothing. While you can still read its receipt, the same arguments return it (`replayed`); other arguments return `conflict`. A refusal writes nothing. Answers the outcome with its receipt (the new responsibility's id and version are in it); `answer: \"full\"` adds `readback`, the responsibility as you read it after the write."
            }
            Self::Delegate => {
                "Record that you, the responsible party, delegated a child piece of work: `child_work_id` is a child item of the responsibility's work that the party `to` holds. That party becomes responsible for the child, and the child keeps this responsibility as its parent. Pass the responsibility's `version` as you read it as `expected_version`, and an `input_key` you choose for this one input. Answers the outcome with its receipt; `answer: \"full\"` adds `readback`, the responsibility as you read it after the write."
            }
            Self::Name => {
                "Name a participant of a responsibility you answer for, as `consulted` or `informed`. A participant is told what is proposed and ruled and can answer a proposal; it cannot rule. Pass the responsibility's `version` as `expected_version` and an `input_key` you choose for this one input. Answers the outcome with its receipt; `answer: \"full\"` adds `readback`, the responsibility as you read it after the write."
            }
            Self::BindDecider => {
                "Record the decider of a responsibility you answer for, with the `scope` (topics) it decides. It is recorded only where the host says that this party holds a decision grant for that scope and work; naming a party gives it no right. `authority_not_live` means the host gives no such grant. Pass the responsibility's `version` as `expected_version` and an `input_key` you choose for this one input. Answers the outcome with its receipt; `answer: \"full\"` adds `readback`, the responsibility as you read it after the write."
            }
            Self::Propose => {
                "Put a question to the decider of a responsibility you take part in. Supply `question` or, only if your host offered an exact source for publication, `source_handle` alone without `question` or `affects`. Your host must authorize the original for all register readers. You remain the filer. `scope` names the topics the decision is about; `affects` names the work a ruling on it affects (the responsibility's own work when left out; otherwise that work or work delegated under it). Pass the responsibility's `version` as `expected_version` and an `input_key` you choose for this one input. Answers the outcome with its receipt; `answer: \"full\"` adds `readback`, the responsibility as you read it after the write."
            }
            Self::Answer => {
                "Answer an open proposal as a participant. Put your reading in `text`. To interpret a passage, supply `interpretation` with an exact quote from the proposal and your judgment of its force, certainty and duration in context. The register checks the quote and leaves meaning to you. An answer grants no authority and makes no decision. Pass the responsibility's version as `expected_version`. Reuse `input_key` only to retry the same input. Set `answer` to \"full\" for your readback alongside the receipt."
            }
            Self::Rule => {
                "Approve or reject an open proposal as its host-bound decider. State the ruling in `statement` and give your own brief `reason` for this decision when available. Each exception may name one affected work item. To replace an operative ruling, set `supersedes` to its ID. The proposal must cover its scope and affected work. The host checks your grant at commit. Pass the responsibility's version as `expected_version`. Reuse `input_key` only to retry the same input. Set `answer` to \"full\" for your readback alongside the receipt."
            }
            Self::TakeOver => {
                "Take over the responsibility that stands for a work item, as the member the host seated on it after the earlier responsible party. You become the responsible party and the earlier one is kept as your predecessor. Read `version` with workgraph_register_succession first and pass it as `expected_version`. A caller the host did not seat on it is refused `not_the_successor`, whether or not a responsibility stands for the work; a name shared with the earlier party gives no right. While the host cannot read its own record, a caller that takes no part is answered `authority_not_known` where a responsibility stands: make the same call again. Answers the outcome with its receipt; `answer: \"full\"` adds `readback`, the responsibility as you read it after the write."
            }
            Self::Succession => {
                "Read what a take-over must name: the id and the version of the responsibility that stands for a work item. It is answered to a party that takes part and to the member the host seated on the responsibility; everybody else is answered `responsibility_not_found`, exactly as if none stood. While the host cannot read its own record, a caller that takes no part is answered `authority_not_known` where a responsibility stands: make the same call again."
            }
            Self::Revoke => {
                "Revoke your operative ruling with a nonblank reason. This stops future reliance without a replacement or any revival of earlier rulings. Only its original decider with current authority can revoke. Pass the responsibility's version as expected_version and reuse input_key only for a retry. Set answer to full to include your readback."
            }
            Self::Spend => {
                "Consume your current one-time approval for the single action identified by action_id. Only the original decider with current authority can spend. This records the use and does not run the action. Pass the responsibility's version as expected_version and reuse input_key only for a retry. Set answer to full to include your readback."
            }
            Self::Delete => {
                "Soft-delete your ruling with a nonblank reason. The ruling leaves use permanently and remains in audit history, including any earlier withdrawal. Only its original decider with current authority can delete. Pass the responsibility's version as expected_version and reuse input_key only for a retry. Set answer to full to include your readback."
            }
            Self::Read => {
                "Read a responsibility you take part in by exactly one of responsibility_id or work_id. Omit filters for full history. Pass ruling_id to trace one exact decision, its decider, grant, reason if recorded and visible local proposal. A participant's interpretation is separate from the ruling. Pass topic instead for all operative rulings affecting this work on that exact topic, including rejections. Check exceptions. Neither a past decision nor an empty result grants permission. An inaccessible responsibility answers responsibility_not_found."
            }
        }
    }

    fn schema(self) -> Value {
        match self {
            Self::Open => open_schema(),
            Self::Delegate => on_responsibility_schema(
                &[
                    ("child_work_id", work_id_schema("The child work item.")),
                    (
                        "to",
                        designation_schema("The party the child work was delegated to"),
                    ),
                ],
                &["child_work_id", "to"],
            ),
            Self::Name => on_responsibility_schema(
                &[
                    ("participant", designation_schema("The participant")),
                    (
                        "role",
                        json!({ "type": "string", "enum": ["consulted", "informed"] }),
                    ),
                ],
                &["participant", "role"],
            ),
            Self::BindDecider => on_responsibility_schema(
                &[
                    ("decider", designation_schema("The decider")),
                    ("scope", scope_schema()),
                ],
                &["decider", "scope"],
            ),
            Self::Propose => on_responsibility_schema(
                &[
                    ("scope", scope_schema()),
                    (
                        "affects",
                        json!({
                            "type": "array",
                            "description": "The work items a ruling on this affects. Left out: the responsibility's own work.",
                            "items": { "type": "string" }
                        }),
                    ),
                    (
                        "question",
                        json!({ "type": "string", "description": "Your question. Omit only with source_handle." }),
                    ),
                    (
                        "source_handle",
                        json!({ "type": "string", "description": "Opaque host selector for verbatim publication on this responsibility's own work. Excludes question and affects. Disabled by default." }),
                    ),
                ],
                &["scope"],
            ),
            Self::Answer => on_responsibility_schema(
                &[
                    ("proposal_id", proposal_id_schema()),
                    (
                        "text",
                        json!({ "type": "string", "description": "Your answer or reading of the proposal." }),
                    ),
                    ("interpretation", interpretation_schema()),
                ],
                &["proposal_id", "text"],
            ),
            Self::Rule => on_responsibility_schema(
                &[
                    ("proposal_id", proposal_id_schema()),
                    (
                        "verdict",
                        json!({ "type": "string", "enum": ["approved", "rejected"] }),
                    ),
                    (
                        "statement",
                        json!({ "type": "string", "description": "The ruling, for a reader." }),
                    ),
                    (
                        "reason",
                        json!({ "type": "string", "description": "Why you made this decision, in your own words." }),
                    ),
                    (
                        "exceptions",
                        json!({
                            "type": "array",
                            "description": "What the ruling does not cover.",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "work": {
                                        "type": "string",
                                        "description": "A work item the proposal affects, when the exception is about one."
                                    },
                                    "text": { "type": "string" }
                                },
                                "required": ["text"],
                                "additionalProperties": false
                            }
                        }),
                    ),
                    (
                        "supersedes",
                        json!({
                            "type": "string",
                            "description": "The `id` of an operative ruling of this responsibility that this ruling replaces."
                        }),
                    ),
                ],
                &["proposal_id", "verdict", "statement"],
            ),
            Self::Revoke | Self::Delete => withdrawal_schema(
                "reason",
                "Why you are withdrawing this ruling. Give a nonblank reason for the audit history.",
            ),
            Self::Spend => withdrawal_schema(
                "action_id",
                "Exact identifier of the action using this one-time approval. No surrounding whitespace.",
            ),
            Self::TakeOver => object(
                serde_json::Map::from_iter([
                    (
                        "work_id".to_string(),
                        work_id_schema("The work item the responsibility stands for."),
                    ),
                    ("expected_version".to_string(), expected_version_schema()),
                    ("input_key".to_string(), input_key_schema()),
                    ("answer".to_string(), write_answer_schema()),
                ]),
                &["work_id", "expected_version", "input_key"],
            ),
            Self::Succession => object(
                serde_json::Map::from_iter([(
                    "work_id".to_string(),
                    work_id_schema("The work item the responsibility stands for."),
                )]),
                &["work_id"],
            ),
            Self::Read => object(
                serde_json::Map::from_iter([
                    ("responsibility_id".to_string(), responsibility_id_schema()),
                    (
                        "work_id".to_string(),
                        work_id_schema("The work item the responsibility stands for."),
                    ),
                    (
                        "ruling_id".to_string(),
                        json!({
                            "type": "string",
                            "description": "Exact ruling ID, even if replaced. Exclude topic. A missing or ambiguous ID gives a null trace."
                        }),
                    ),
                    (
                        "topic".to_string(),
                        json!({
                            "type": "string",
                            "description": "Exact decision topic for the responsibility's own work. Exclude ruling_id."
                        }),
                    ),
                ]),
                &[],
            ),
        }
    }

    /// The register tool named `name`, if it is one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::iter().find(|contract| contract.name() == name)
    }

    /// What the surface that serves this tool declares of it to a tool
    /// access policy, as the item tools' catalog does for its calls
    /// (`WorkGraphToolContract::mutation_class`): the two reads are
    /// read-only (each reads the register and asks the host its own facts,
    /// and writes no step), every step of the register is mutating. No
    /// wildcard arm: a tool added to the catalog declares itself here.
    pub(crate) const fn mutation_class(self) -> meerkat_core::ToolMutationClass {
        match self {
            Self::Succession | Self::Read => meerkat_core::ToolMutationClass::ReadOnly,
            Self::Open
            | Self::Delegate
            | Self::Name
            | Self::BindDecider
            | Self::Propose
            | Self::Answer
            | Self::Rule
            | Self::Revoke
            | Self::Spend
            | Self::Delete
            | Self::TakeOver => meerkat_core::ToolMutationClass::Mutating,
        }
    }

    fn parse(name: &str) -> Result<Self, WorkGraphToolError> {
        Self::from_name(name).ok_or_else(|| {
            WorkGraphToolError::new(
                WorkGraphToolErrorCode::NotFound,
                format!("unknown WorkGraph register tool '{name}'"),
            )
        })
    }
}

/// The names of the register tools, in catalog order.
pub fn work_register_tool_names() -> Vec<&'static str> {
    WorkRegisterToolContract::iter()
        .map(WorkRegisterToolContract::name)
        .collect()
}

/// The register tools as tool definitions (`name`, `description`,
/// `inputSchema`), in catalog order.
pub fn work_register_tools_list() -> Vec<Value> {
    WorkRegisterToolContract::iter()
        .map(|contract| tool(contract.name(), contract.description(), contract.schema()))
        .collect()
}

/// Why a register tool call did not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkRegisterToolError {
    /// The register service refused the call and nothing was written. The
    /// value is the service's own, unchanged.
    Refused(WorkRegisterRefusal),
    /// Anything else, as the WorkGraph tools report it: an unknown tool,
    /// malformed arguments, a WorkGraph error.
    Tool(WorkGraphToolError),
}

/// The text a caller reads: the failure's own text and its code, in the
/// form the item tools use. For a refusal both are the refusal's own.
impl std::fmt::Display for WorkRegisterToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "{refusal} (code {})", refusal.code()),
            Self::Tool(error) => write!(f, "{} (code {})", error.message, error.code),
        }
    }
}

impl std::error::Error for WorkRegisterToolError {}

impl WorkRegisterToolError {
    /// The refusal, when the register service refused the call.
    pub const fn refusal(&self) -> Option<&WorkRegisterRefusal> {
        match self {
            Self::Refused(refusal) => Some(refusal),
            Self::Tool(_) => None,
        }
    }

    /// This error as a tool call's error.
    ///
    /// A refusal keeps its typed form beside its text: the error's data is
    /// `{"refusal": {"code": ...}}`, whose `code` is one of
    /// [`WORK_REGISTER_REFUSAL_CODES`](crate::WORK_REGISTER_REFUSAL_CODES);
    /// a stale version also carries the `expected` and the `current`
    /// version. Every other failure is reported exactly as the item tools
    /// report theirs.
    pub fn into_tool_error(self) -> ToolError {
        let message = self.to_string();
        match self {
            Self::Refused(refusal) => {
                ToolError::execution_failed_with_data(message, json!({ "refusal": wire(&refusal) }))
            }
            Self::Tool(_) => ToolError::execution_failed(message),
        }
    }
}

/// A refusal's typed form on the wire: its code, and the versions of the
/// one refusal that names them.
fn wire(refusal: &WorkRegisterRefusal) -> Value {
    match refusal {
        WorkRegisterRefusal::StaleRegisterVersion { expected, current } => json!({
            "code": refusal.code(),
            "expected": expected,
            "current": current,
        }),
        other => json!({ "code": other.code() }),
    }
}

impl From<WorkGraphToolError> for WorkRegisterToolError {
    fn from(error: WorkGraphToolError) -> Self {
        Self::Tool(error)
    }
}

impl From<WorkRegisterError> for WorkRegisterToolError {
    fn from(error: WorkRegisterError) -> Self {
        match error {
            WorkRegisterError::Refused(refusal) => Self::Refused(refusal),
            WorkRegisterError::Graph(error) => Self::Tool(map_error(error)),
        }
    }
}

/// Arguments of `workgraph_register_open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterOpenArgs {
    /// The work item the caller holds.
    pub work_id: WorkItemId,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with; the receipt where not stated.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_delegate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterDelegateArgs {
    /// The responsibility.
    pub responsibility_id: WorkResponsibilityId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The child work item.
    pub child_work_id: WorkItemId,
    /// The party the child work was delegated to, as a designation. It
    /// selects and grants nothing.
    pub to: WorkOrderDesignation,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with; the receipt where not stated.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterNameArgs {
    /// The responsibility.
    pub responsibility_id: WorkResponsibilityId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The participant, as a designation.
    pub participant: WorkOrderDesignation,
    /// Consulted or informed.
    pub role: WorkParticipantRole,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with; the receipt where not stated.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_bind_decider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterBindDeciderArgs {
    /// The responsibility.
    pub responsibility_id: WorkResponsibilityId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The decider, as a designation. It gives no right: the host's grant
    /// does.
    pub decider: WorkOrderDesignation,
    /// The topics the decider decides.
    pub scope: WorkDecisionScope,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with; the receipt where not stated.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_propose`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterProposeArgs {
    /// The responsibility.
    pub responsibility_id: WorkResponsibilityId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The topics the decision is about.
    pub scope: WorkDecisionScope,
    /// The work a ruling on it affects; the responsibility's own work when
    /// empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affects: Vec<WorkItemId>,
    /// The question, for a reader.
    pub question: String,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with; the receipt where not stated.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Alternative arguments of `workgraph_register_propose` for a member
/// nominating a host-selected source. No text or additional work is accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterSourceProposalArgs {
    /// The responsibility whose own work the proposal concerns.
    pub responsibility_id: WorkResponsibilityId,
    /// The version the member read.
    pub expected_version: u64,
    /// Topics for the decision.
    pub scope: WorkDecisionScope,
    /// The host's opaque selector, never a disclosure or publication grant.
    pub source_handle: crate::WorkInstructionSourceHandle,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// The receipt unless a full readback was requested.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterAnswerArgs {
    /// The responsibility.
    pub responsibility_id: WorkResponsibilityId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The proposal.
    pub proposal_id: WorkProposalId,
    /// The participant's answer or reading of the proposal.
    pub text: String,
    /// The passage and the participant's judgment about its meaning.
    #[serde(
        default,
        deserialize_with = "interpretation_arg",
        skip_serializing_if = "Option::is_none"
    )]
    pub interpretation: Option<WorkDecisionInterpretation>,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with; the receipt where not stated.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_rule`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterRuleArgs {
    /// The responsibility.
    pub responsibility_id: WorkResponsibilityId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The proposal.
    pub proposal_id: WorkProposalId,
    /// The verdict.
    pub verdict: WorkVerdict,
    /// The ruling's statement, for a reader.
    pub statement: String,
    /// The decider's own reason at the time of the ruling.
    #[serde(
        default,
        deserialize_with = "reason_arg",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
    /// What the ruling does not cover.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<WorkRegisterExceptionArg>,
    /// An operative ruling of this responsibility that this one replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<WorkRulingId>,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with; the receipt where not stated.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

// Serde also accepts positional structs and object-shaped unit variants.
// The tool advertises only a named object of strings. Omission is allowed,
// but an explicit null must not silently discard a reading or reason.
fn interpretation_arg<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<WorkDecisionInterpretation>, D::Error> {
    let fields = serde_json::Map::<String, Value>::deserialize(deserializer)?;
    if fields.values().any(|value| !value.is_string()) {
        return Err(serde::de::Error::custom(
            "interpretation fields must be strings",
        ));
    }
    serde_json::from_value(Value::Object(fields))
        .map(Some)
        .map_err(serde::de::Error::custom)
}

fn reason_arg<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

/// One exception of a ruling, as a tool states it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterExceptionArg {
    /// The affected work item the exception is about, where it is about
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<WorkItemId>,
    /// The exception, for a reader.
    pub text: String,
}

impl From<WorkRegisterExceptionArg> for WorkRulingException {
    fn from(exception: WorkRegisterExceptionArg) -> Self {
        match exception.work {
            Some(work) => Self::about(work, exception.text),
            None => Self::general(exception.text),
        }
    }
}

/// Arguments of `workgraph_register_revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterRevokeArgs {
    /// The responsibility the ruling was made on.
    pub responsibility_id: WorkResponsibilityId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The ruling to withdraw.
    pub ruling_id: WorkRulingId,
    /// The original decider's reason for withdrawing the ruling.
    pub reason: String,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with, by default the receipt.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_delete`. The tool name selects the
/// transition. Both steps require the same fields and a nonblank reason.
pub type WorkRegisterDeleteArgs = WorkRegisterRevokeArgs;

/// Arguments of `workgraph_register_spend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterSpendArgs {
    /// The responsibility the ruling was made on.
    pub responsibility_id: WorkResponsibilityId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The one-time approval being consumed.
    pub ruling_id: WorkRulingId,
    /// Stable identifier of the action using the approval.
    pub action_id: String,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with, by default the receipt.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_take_over`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterTakeOverArgs {
    /// The work item the responsibility stands for.
    pub work_id: WorkItemId,
    /// The responsibility version the caller read.
    pub expected_version: u64,
    /// The caller's key for this one input.
    pub input_key: WorkAdmissionKey,
    /// What the call answers with; the receipt where not stated.
    #[serde(default, skip_serializing_if = "WorkRegisterWriteAnswer::is_receipt")]
    pub answer: WorkRegisterWriteAnswer,
}

/// Arguments of `workgraph_register_succession`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterSuccessionArgs {
    /// The work item the responsibility stands for.
    pub work_id: WorkItemId,
}

/// Identify a responsibility by id or work, optionally narrowing the read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterReadArgs {
    /// The responsibility, by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub responsibility_id: Option<WorkResponsibilityId>,
    /// The responsibility, by the work item it stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<WorkItemId>,
    /// One exact historical or current ruling. Mutually exclusive with topic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruling_id: Option<WorkRulingId>,
    /// Operative rulings on this exact topic for this responsibility's work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<WorkDecisionTopic>,
}

/// What a register tool that writes answers with: its `answer` argument.
///
/// A call that names none is answered the receipt. Any other word is
/// refused as an invalid argument before anything is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkRegisterWriteAnswer {
    /// The service's outcome with its receipt, and nothing else.
    #[default]
    Receipt,
    /// The same outcome and, beside it as `readback`, the responsibility
    /// as the caller reads it after the write: the document
    /// `workgraph_register_read` answers that caller. The read is made
    /// when the call is answered: for a repeated call (`replayed`) it is
    /// the responsibility as the caller may read it by then. `readback` is
    /// absent where the outcome holds no receipt (a conflict) and where
    /// the caller's own read is refused or fails. A new commit keeps its
    /// acknowledgement. A replay returns the earlier receipt only if the
    /// caller can still read what that receipt names.
    Full,
}

impl WorkRegisterWriteAnswer {
    fn is_receipt(&self) -> bool {
        *self == Self::Receipt
    }
}

/// Run one register tool on `service`, as the actor the host bound on it.
///
/// The eleven tools that make an input answer the service's
/// [`WorkRegisterOutcome`](crate::WorkRegisterOutcome) (`committed` or
/// `replayed` with the receipt, `conflict` for a key already used for
/// another input), and with `answer: "full"` the caller's own readback of
/// the responsibility beside it ([`WorkRegisterWriteAnswer`]);
/// `workgraph_register_succession` answers a
/// [`WorkSuccessionRead`](crate::WorkSuccessionRead) and
/// `workgraph_register_read` a [`WorkRegisterReadback`](crate::WorkRegisterReadback)
/// or an explicit ruling trace or topic selection from that same read.
pub async fn handle_work_register_tools_call(
    service: &WorkRegisterService,
    name: &str,
    arguments: &Value,
) -> Result<Value, WorkRegisterToolError> {
    let (input, key, answer) = match WorkRegisterToolContract::parse(name)? {
        WorkRegisterToolContract::Open => {
            let args: WorkRegisterOpenArgs = parse(arguments)?;
            (
                WorkRegisterInput::open(args.work_id),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::Delegate => {
            let args: WorkRegisterDelegateArgs = parse(arguments)?;
            (
                WorkRegisterInput::delegate(
                    args.responsibility_id,
                    args.expected_version,
                    args.child_work_id,
                    args.to,
                ),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::Name => {
            let args: WorkRegisterNameArgs = parse(arguments)?;
            (
                WorkRegisterInput::name(
                    args.responsibility_id,
                    args.expected_version,
                    args.participant,
                    args.role,
                ),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::BindDecider => {
            let args: WorkRegisterBindDeciderArgs = parse(arguments)?;
            (
                WorkRegisterInput::bind_decider(
                    args.responsibility_id,
                    args.expected_version,
                    args.decider,
                    args.scope,
                ),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::Propose if arguments.get("source_handle").is_some() => {
            let args: WorkRegisterSourceProposalArgs = parse(arguments)?;
            let outcome = service
                .propose_member_instruction(
                    args.input_key,
                    args.responsibility_id,
                    args.expected_version,
                    args.scope,
                    args.source_handle,
                )
                .await?;
            return write_answer(service, outcome, args.answer).await;
        }
        WorkRegisterToolContract::Propose => {
            let args: WorkRegisterProposeArgs = parse(arguments)?;
            (
                WorkRegisterInput::propose(
                    args.responsibility_id,
                    args.expected_version,
                    args.scope,
                    args.question,
                )
                .affecting(args.affects),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::Answer => {
            let args: WorkRegisterAnswerArgs = parse(arguments)?;
            let mut answer = WorkRegisterInput::answer(
                args.responsibility_id,
                args.expected_version,
                args.proposal_id,
                args.text,
            );
            if let Some(interpretation) = args.interpretation {
                answer = answer.with_interpretation(interpretation);
            }
            (answer, args.input_key, args.answer)
        }
        WorkRegisterToolContract::Rule => {
            let args: WorkRegisterRuleArgs = parse(arguments)?;
            let mut rule = WorkRegisterInput::rule(
                args.responsibility_id,
                args.expected_version,
                args.proposal_id,
                args.verdict,
                args.statement,
            );
            if let Some(reason) = args.reason {
                rule = rule.with_reason(reason);
            }
            for exception in args.exceptions {
                rule = rule.with_exception(exception.into());
            }
            if let Some(earlier) = args.supersedes {
                rule = rule.superseding(earlier);
            }
            (rule, args.input_key, args.answer)
        }
        WorkRegisterToolContract::Revoke => {
            let args: WorkRegisterRevokeArgs = withdrawal_args(arguments)?;
            (
                WorkRegisterInput::revoke(
                    args.responsibility_id,
                    args.expected_version,
                    args.ruling_id,
                    args.reason,
                ),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::Spend => {
            let args: WorkRegisterSpendArgs = withdrawal_args(arguments)?;
            (
                WorkRegisterInput::spend(
                    args.responsibility_id,
                    args.expected_version,
                    args.ruling_id,
                    args.action_id,
                ),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::Delete => {
            let args: WorkRegisterDeleteArgs = withdrawal_args(arguments)?;
            (
                WorkRegisterInput::delete(
                    args.responsibility_id,
                    args.expected_version,
                    args.ruling_id,
                    args.reason,
                ),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::TakeOver => {
            let args: WorkRegisterTakeOverArgs = parse(arguments)?;
            (
                WorkRegisterInput::take_over(args.work_id, args.expected_version),
                args.input_key,
                args.answer,
            )
        }
        WorkRegisterToolContract::Succession => {
            let args: WorkRegisterSuccessionArgs = parse(arguments)?;
            return encode(&service.succession_for_work(&args.work_id).await?);
        }
        WorkRegisterToolContract::Read => {
            let args: WorkRegisterReadArgs = parse(arguments)?;
            if args.ruling_id.is_some() && args.topic.is_some() {
                return Err(WorkGraphToolError::new(
                    WorkGraphToolErrorCode::InvalidArguments,
                    "invalid WorkGraph arguments: pass at most one of `ruling_id` and `topic`",
                )
                .into());
            }
            let read = match (args.responsibility_id, args.work_id) {
                (Some(id), None) => service.readback(&id).await?,
                (None, Some(work)) => service.readback_for_work(&work).await?,
                _ => {
                    return Err(WorkGraphToolError::new(
                        WorkGraphToolErrorCode::InvalidArguments,
                        "invalid WorkGraph arguments: pass exactly one of `responsibility_id` and `work_id`",
                    )
                    .into());
                }
            };
            if let Some(id) = args.ruling_id {
                return Ok(json!({"ruling_id": id, "trace": read.decision_trace_by_id(&id)}));
            }
            if let Some(topic) = args.topic {
                let work = &read.responsibility.work;
                let operative: Vec<_> = read.operative_for_action(work, &topic).collect();
                return Ok(json!({"work_id": work, "topic": topic, "operative": operative}));
            }
            return encode(&read);
        }
    };
    let outcome = service.input(WorkRegisterRequest::new(key, input)).await?;
    write_answer(service, outcome, answer).await
}

// A positional struct could silently swap the ruling, reason and key.
// Require the same named object advertised to the member.
fn withdrawal_args<T: serde::de::DeserializeOwned>(args: &Value) -> Result<T, WorkGraphToolError> {
    if !args.is_object() {
        return Err(WorkGraphToolError::new(
            WorkGraphToolErrorCode::InvalidArguments,
            "expected named arguments for the ruling",
        ));
    }
    parse(args)
}

async fn write_answer(
    service: &WorkRegisterService,
    outcome: crate::WorkRegisterOutcome,
    answer: WorkRegisterWriteAnswer,
) -> Result<Value, WorkRegisterToolError> {
    let mut value = encode(&outcome)?;
    if answer == WorkRegisterWriteAnswer::Receipt {
        return Ok(value);
    }
    let Some(receipt) = outcome.receipt() else {
        return Ok(value);
    };
    let Ok(readback) = service.readback(&receipt.responsibility_id).await else {
        // A fresh write keeps its acknowledgement. For a replay, do not
        // disclose an earlier receipt on a seat or audience the read lost.
        // An unrelated hidden delegation need not hide the receipt itself.
        if matches!(outcome, crate::WorkRegisterOutcome::Replayed { .. }) {
            service.require_replay_reader(receipt).await?;
        }
        return Ok(value);
    };
    if let (Value::Object(fields), Ok(readback)) = (&mut value, encode(&readback)) {
        fields.insert("readback".to_string(), readback);
    }
    Ok(value)
}

/// A tool answer in its wire form.
fn encode<T: Serialize>(answer: &T) -> Result<Value, WorkRegisterToolError> {
    serde_json::to_value(answer).map_err(|error| {
        WorkRegisterToolError::Tool(WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            format!("WorkGraph register answer is not encodable: {error}"),
        ))
    })
}

/// A designation: who is meant, by what the caller knows.
fn designation_schema(role: &str) -> Value {
    json!({
        "type": "object",
        "description": format!(
            "{role}. `kind` `local` with `key`: an owner of this graph by its owner key (a mob member's key is kind `agent`, id `mob/<mob id>/agent/<member name>`). The other side of an exchange is no party of the register. It selects a party and grants nothing."
        ),
        "properties": {
            "kind": { "type": "string", "enum": ["local"] },
            "key": owner_key_schema()
        },
        "required": ["kind", "key"],
        "additionalProperties": false
    })
}

/// The scope's schema says "at least one" in words only: an empty scope is
/// refused when the arguments are read, and the schema keeps to the
/// keywords the item and the order tools' schemas use.
fn scope_schema() -> Value {
    json!({
        "type": "array",
        "description": "The topics of the decision, as the host names them (for example `release.cut`). At least one.",
        "items": { "type": "string" }
    })
}

fn interpretation_schema() -> Value {
    json!({
        "type": "object",
        "description": "Your interpretation of one passage in the proposal.",
        "properties": {
            "quote": {
                "type": "string",
                "description": "An exact, contiguous passage from the proposal's question."
            },
            "strength": {
                "type": "string",
                "enum": ["preference", "request", "requirement", "prohibition", "permission", "uncertain"],
                "description": "How you understand the force of these words."
            },
            "certainty": {
                "type": "string",
                "enum": ["high", "medium", "low"],
                "description": "Your confidence in this reading."
            },
            "duration": {
                "type": "string",
                "enum": ["once", "standing", "unspecified"],
                "description": "How long the passage applies. Use unspecified when unclear."
            },
            "context": {
                "type": "string",
                "description": "Explain the circumstances, scope, exceptions and any uncertainty."
            }
        },
        "required": ["quote", "strength", "certainty", "duration", "context"],
        "additionalProperties": false
    })
}

fn input_key_schema() -> Value {
    json!({
        "type": "string",
        "description": "A key you choose for this input. Retrying a recorded key writes nothing. You receive its first receipt for the same arguments, or a conflict for other arguments, only while you may read what the receipt names."
    })
}

fn write_answer_schema() -> Value {
    json!({
        "type": "string",
        "enum": ["receipt", "full"],
        "description": "What the call answers with. `receipt` (the default): the outcome and its receipt. `full`: the same, and beside it as `readback` the responsibility as you read it after the write (what workgraph_register_read answers you). Any other word is refused and nothing is written."
    })
}

fn expected_version_schema() -> Value {
    json!({
        "type": "integer",
        "minimum": 0,
        "description": "The responsibility's `version` as you last read it."
    })
}

fn responsibility_id_schema() -> Value {
    json!({ "type": "string", "description": "The responsibility's `id`." })
}

fn proposal_id_schema() -> Value {
    json!({ "type": "string", "description": "The proposal's `id`." })
}

fn work_id_schema(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn withdrawal_schema(field: &str, description: &str) -> Value {
    on_responsibility_schema(
        &[
            (
                "ruling_id",
                json!({ "type": "string", "description": "The exact ruling ID on this responsibility." }),
            ),
            (
                field,
                json!({ "type": "string", "description": description }),
            ),
        ],
        &["ruling_id", field],
    )
}

fn open_schema() -> Value {
    object(
        serde_json::Map::from_iter([
            (
                "work_id".to_string(),
                work_id_schema("A work item you hold."),
            ),
            ("input_key".to_string(), input_key_schema()),
            ("answer".to_string(), write_answer_schema()),
        ]),
        &["work_id", "input_key"],
    )
}

/// The schema of an input on a responsibility: the responsibility, the
/// version read and the key, and what the input adds.
fn on_responsibility_schema(extra: &[(&str, Value)], extra_required: &[&str]) -> Value {
    let mut properties = serde_json::Map::from_iter([
        ("responsibility_id".to_string(), responsibility_id_schema()),
        ("expected_version".to_string(), expected_version_schema()),
        ("input_key".to_string(), input_key_schema()),
        ("answer".to_string(), write_answer_schema()),
    ]);
    for (name, schema) in extra {
        properties.insert((*name).to_string(), schema.clone());
    }
    let mut required = vec!["responsibility_id", "expected_version", "input_key"];
    required.extend_from_slice(extra_required);
    object(properties, &required)
}
