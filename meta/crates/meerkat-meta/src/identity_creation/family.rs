//! The `meta/identity/*` family as Rust types: one typed request per
//! operation, its typed answer, and the one trait every surface calls.
//!
//! A surface (a host method, an agent tool, an SDK behind the host methods,
//! the console) owns no meaning: it attributes the requester from its
//! transport ([`ChangeRequester`]), names the operation
//! ([`OperationId::for_request`], [`OperationId::for_tool_call`]), builds
//! the operation's request and calls [`IdentityFamily`]. The family's
//! implementation normalizes the request against the host's rules, decides
//! what consent it gets, and commits it through the executor seam
//! ([`super::IdentityChangeExecutor`]); it is not in this module.
//!
//! Writes: create (1 to 256 agents, all or nothing), update, archive,
//! unarchive, remove, adopt, withdraw, changes hold, settle preparation.
//! Reads: list, get, operation, directory, plan. A read never wakes an
//! agent.
//!
//! The types here are the one spelling of the family for every surface:
//! a host method's params, an agent tool's arguments, an SDK's call and the
//! console's form are these, field for field, and an unknown field is
//! refused. A create names `agents: [{name, profile, display_name?,
//! instructions?, context?, labels?, first_message?, peers?}]`; a change of
//! one agent names it `name`; an outcome names `agents[].name`. A refusal's
//! `field` is a path into the request as written here (`agents[0].name`,
//! `agents[0].peers[1]`, `set.labels`, `peers_add[0]`).

use std::collections::BTreeMap;

use async_trait::async_trait;
use meerkat_core::ContentInput;
use meerkat_mob::{MobHandle, MobRuntimeMode, ProfileName};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::identity_first::{AgentAddressability, AgentIdentity, DisplayName, DurableAgentSpec};

use super::config::{ApprovalKind, ChangeClass, RequesterKind};
use super::digest::Sha256Digest;
use super::executor::ChangeRequester;
use super::operation::OperationId;
use super::outcome::IdentityOutcome;
use super::policy::IdentityCreationPolicy;
use super::refusal::{IdentityRefusal, IdentityRefusalKind, RequestProblem};
use super::request::{
    AdoptIdentitySpec, ArchiveIdentitySpec, CreateIdentitySpec, RemoveIdentitySpec,
    RequestEnvelope, UnarchiveIdentitySpec, UpdateIdentitySpec,
};
use super::request::{Requester, SourceEvidence, UpdateSetSpec};
use super::schedules::SchedulesFollowed;
use super::tool_overrides::{AgentToolOverrides, ToolOverridesRequest, ToolsBySurface};
use super::tools_read::{ReadTools, ToolsPage};

fn malformed(field: impl Into<String>) -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
        problem: RequestProblem::Malformed,
    })
    .at(field)
}

/// One agent of a create, as every surface writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AgentSpec {
    /// Its name: unique in the mob, and never available again once the
    /// agent is removed.
    pub name: String,
    /// Its profile, one of the mob's: it gives the agent's model, tools and
    /// skills.
    pub profile: String,
    /// Its display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Its instructions: its standing brief.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instructions: Vec<String>,
    /// Its context: descriptive, never authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    /// Its labels.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// Its first message: its first turn, run once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_message: Option<ContentInput>,
    /// Explicit peers by name, in this mob or in the same create. Applicable
    /// profile and orchestrator wiring rules can add other connections.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<String>,
    /// Who reaches it: `addressable`, which an absent member means, or
    /// `internal_only`. The member and the values of a roster row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addressability: Option<AgentAddressability>,
    /// How it runs: `autonomous_host` or `turn_driven`; absent, as its
    /// profile says. The member and the values of a roster row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode_override: Option<MobRuntimeMode>,
    /// Its tool overrides: the tool families it mounts beyond, or short
    /// of, its profile's (`{"families": {"shell": "enable"}}`); absent, it
    /// follows its profile in every family. No member of a roster row: an
    /// agent a request created holds them in its record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_overrides: Option<ToolOverridesRequest>,
    /// Optional Console section. This value is never a label or a policy input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_group: Option<String>,
}

impl AgentSpec {
    /// The agent `name` of `profile`, with nothing else set.
    pub fn new(name: impl Into<String>, profile: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            profile: profile.into(),
            display_name: None,
            instructions: Vec::new(),
            context: None,
            labels: BTreeMap::new(),
            first_message: None,
            peers: Vec::new(),
            addressability: None,
            runtime_mode_override: None,
            tool_overrides: None,
            presentation_group: None,
        }
    }

    /// The agent as normalization takes it, as the agent at `index` of its
    /// create: refused `invalid_name` at `agents[index].name` for a name
    /// that is no agent name, and `invalid_request` at
    /// `agents[index].display_name` for an empty display name.
    pub fn to_create_spec(&self, index: usize) -> Result<CreateIdentitySpec, IdentityRefusal> {
        let identity = AgentIdentity::parse(&self.name).map_err(|_| {
            IdentityRefusal::new(IdentityRefusalKind::InvalidName)
                .at(format!("agents[{index}].name"))
        })?;
        let display_name = self
            .display_name
            .as_deref()
            .map(DisplayName::parse)
            .transpose()
            .map_err(|_| malformed(format!("agents[{index}].display_name")))?;
        let mut spec = CreateIdentitySpec::new(DurableAgentSpec {
            identity,
            profile: ProfileName::from(self.profile.as_str()),
            addressability: self.addressability.unwrap_or_default(),
            display_name,
            labels: self.labels.clone(),
            context: self.context.clone(),
            additional_instructions: self.instructions.clone(),
            initial_message: self.first_message.clone(),
            runtime_mode_override: self.runtime_mode_override,
            backend: None,
            binding: None,
            placement: None,
        });
        spec.peers = self.peers.clone();
        spec.tool_overrides = self.tool_overrides.clone();
        spec.presentation_group = self.presentation_group.clone();
        Ok(spec)
    }
}

/// A create of 1 to 256 agents, all or nothing, as every surface writes
/// it. The agents may name each other as peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CreateAgents {
    /// The caller's id of the request: the same id and request return the
    /// same state. The host plane gives one; a tool call may leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The agents.
    pub agents: Vec<AgentSpec>,
    /// Who proposed the request: the host plane's, recorded and never
    /// authority. An agent's call carries none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposer: Option<String>,
    /// Host-attested source evidence: the host plane's, recorded and never
    /// authority. An agent's call carries none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence: Option<SourceEvidence>,
}

impl CreateAgents {
    /// A create of `agents`.
    pub fn new(agents: Vec<AgentSpec>) -> Self {
        Self {
            request_id: None,
            agents,
            proposer: None,
            source_evidence: None,
        }
    }

    /// The agents as normalization takes them, in the order written.
    pub fn to_create_specs(&self) -> Result<Vec<CreateIdentitySpec>, IdentityRefusal> {
        self.agents
            .iter()
            .enumerate()
            .map(|(index, agent)| agent.to_create_spec(index))
            .collect()
    }

    /// What the host plane adds to the request.
    pub fn envelope(&self) -> RequestEnvelope {
        envelope(self.proposer.as_ref(), self.source_evidence.as_ref())
    }
}

fn envelope(
    proposer: Option<&String>,
    source_evidence: Option<&SourceEvidence>,
) -> RequestEnvelope {
    RequestEnvelope {
        proposer: proposer.cloned(),
        source_evidence: source_evidence.cloned(),
    }
}

/// What an update sets. An absent member is unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AgentSet {
    /// The display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// The instructions, replaced whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<Vec<String>>,
    /// The context, replaced whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    /// Labels to set: each key takes its value, and the agent's other
    /// labels stay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    /// Label keys to remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels_remove: Vec<String>,
    /// The profile: the agent moves to it, on the same conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Select one model from the choices offered for this agent's profile.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::model_choice::present_model"
    )]
    pub model: Option<super::AgentModelChoice>,
    /// Remove the model override and follow the profile.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_model: bool,
    /// Who reaches it: `addressable` or `internal_only`, as on a create.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addressability: Option<AgentAddressability>,
    /// How it runs: `autonomous_host` or `turn_driven`, as on a create. An
    /// update sets it and cannot return the agent to its profile's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode_override: Option<MobRuntimeMode>,
    /// Its tool overrides, replaced whole: `{"families": {"shell":
    /// "enable", "memory": "enable"}}`. The agent then overrides exactly
    /// the families named and follows its profile in every other; an empty
    /// value (`{}`) returns it to its profile in every family. They are
    /// saved in the agent's record and take effect at its next build: a
    /// save revokes no grant already issued and stops no call in flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_overrides: Option<ToolOverridesRequest>,
    /// Optional Console section. This value is never a label or a policy input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_group: Option<String>,
    /// Remove the presentation choice without changing any agent labels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_presentation_group: bool,
}

/// An update of one agent, as every surface writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct UpdateAgent {
    /// The caller's id of the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The agent.
    pub name: String,
    /// The digest of the spec the requester read: the agent's `spec_digest`
    /// then. An agent that changed meanwhile answers `stale_spec` with the
    /// current one.
    pub expected_spec_digest: Sha256Digest,
    /// What changes.
    #[serde(default)]
    pub set: AgentSet,
    /// Peers to add, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers_add: Vec<String>,
    /// Peers to remove, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers_remove: Vec<String>,
    /// Who proposed the request: the host plane's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposer: Option<String>,
    /// Host-attested source evidence: the host plane's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence: Option<SourceEvidence>,
}

impl UpdateAgent {
    /// An update of `name`, at the spec whose digest the requester read,
    /// that changes nothing yet.
    pub fn new(name: impl Into<String>, expected_spec_digest: Sha256Digest) -> Self {
        Self {
            request_id: None,
            name: name.into(),
            expected_spec_digest,
            set: AgentSet::default(),
            peers_add: Vec::new(),
            peers_remove: Vec::new(),
            proposer: None,
            source_evidence: None,
        }
    }

    /// The update as normalization takes it. `current_labels` are the
    /// agent's labels now: the labels the update sets and removes are
    /// applied to them, and the result is split by `policy` into the
    /// authority fields and the other labels, each handed on only when it
    /// differs from the agent's. Refused `invalid_request` for a label both
    /// set and removed (at `set.labels_remove`) and for an empty display
    /// name (at `set.display_name`).
    pub fn to_update_spec(
        &self,
        policy: &IdentityCreationPolicy,
        current_labels: &BTreeMap<String, String>,
    ) -> Result<UpdateIdentitySpec, IdentityRefusal> {
        let AgentSet {
            display_name,
            instructions,
            context,
            labels,
            labels_remove,
            profile,
            model,
            clear_model,
            addressability,
            runtime_mode_override,
            tool_overrides,
            presentation_group,
            clear_presentation_group,
        } = &self.set;
        let display_name = display_name
            .as_deref()
            .map(DisplayName::parse)
            .transpose()
            .map_err(|_| malformed("set.display_name"))?;
        let (mut authority_fields, mut descriptive_labels) = (None, None);
        if labels.is_some() || !labels_remove.is_empty() {
            let mut next = current_labels.clone();
            for key in labels_remove {
                // Meta's own label keys are never a request's to remove,
                // as they are never a request's to set: what a caller is
                // shown goes by one of them.
                if super::policy::is_meta_label(key) {
                    return Err(IdentityRefusal::new(IdentityRefusalKind::ReservedKey {
                        key: key.clone(),
                    })
                    .at("set.labels_remove"));
                }
                if labels
                    .as_ref()
                    .is_some_and(|labels| labels.contains_key(key))
                {
                    return Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                        problem: RequestProblem::Conflicting,
                    })
                    .at("set.labels_remove"));
                }
                next.remove(key);
            }
            if let Some(labels) = labels {
                next.extend(labels.clone());
            }
            let split = |labels: &BTreeMap<String, String>| {
                labels
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .partition::<BTreeMap<String, String>, _>(|(key, _)| {
                        policy.authority_field(key).is_some()
                    })
            };
            let (authority, descriptive) = split(&next);
            let (authority_now, descriptive_now) = split(current_labels);
            if authority != authority_now {
                authority_fields = Some(authority);
            }
            if descriptive != descriptive_now {
                descriptive_labels = Some(descriptive);
            }
        }
        Ok(UpdateIdentitySpec {
            identity: self.name.clone(),
            expected_spec_digest: self.expected_spec_digest.clone(),
            set: UpdateSetSpec {
                profile: profile.as_deref().map(ProfileName::from),
                model: super::AgentModelChange::requested(model.as_ref(), *clear_model)?,
                addressability: *addressability,
                runtime_mode_override: *runtime_mode_override,
                display_name,
                additional_instructions: instructions.clone(),
                context: context.clone(),
                descriptive_labels,
                authority_fields,
                peers_add: self.peers_add.clone(),
                peers_remove: self.peers_remove.clone(),
                tool_overrides: tool_overrides.clone(),
                presentation_group: presentation_group.clone(),
                clear_presentation_group: *clear_presentation_group,
                labels_removed_only: labels.is_none() && !labels_remove.is_empty(),
            },
        })
    }

    /// What the host plane adds to the request.
    pub fn envelope(&self) -> RequestEnvelope {
        envelope(self.proposer.as_ref(), self.source_evidence.as_ref())
    }
}

/// A change of one agent as a whole, as every surface writes it: its
/// archive, its unarchive, its removal or its adoption.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AgentRef {
    /// The caller's id of the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The agent.
    pub name: String,
    /// The digest of the spec the requester read.
    pub expected_spec_digest: Sha256Digest,
    /// Who proposed the request: the host plane's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposer: Option<String>,
    /// Host-attested source evidence: the host plane's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence: Option<SourceEvidence>,
}

impl AgentRef {
    /// The agent `name`, at the spec whose digest the requester read.
    pub fn new(name: impl Into<String>, expected_spec_digest: Sha256Digest) -> Self {
        Self {
            request_id: None,
            name: name.into(),
            expected_spec_digest,
            proposer: None,
            source_evidence: None,
        }
    }

    /// The agent's archive, as normalization takes it.
    pub fn to_archive(&self) -> ArchiveIdentitySpec {
        ArchiveIdentitySpec::new(self.name.clone(), self.expected_spec_digest.clone())
    }

    /// The agent's unarchive, as normalization takes it.
    pub fn to_unarchive(&self) -> UnarchiveIdentitySpec {
        UnarchiveIdentitySpec::new(self.name.clone(), self.expected_spec_digest.clone())
    }

    /// The agent's removal, as normalization takes it.
    pub fn to_remove(&self) -> RemoveIdentitySpec {
        RemoveIdentitySpec::new(self.name.clone(), self.expected_spec_digest.clone())
    }

    /// The agent's adoption, as normalization takes it.
    pub fn to_adopt(&self) -> AdoptIdentitySpec {
        AdoptIdentitySpec::new(self.name.clone(), self.expected_spec_digest.clone())
    }

    /// What the host plane adds to the request.
    pub fn envelope(&self) -> RequestEnvelope {
        envelope(self.proposer.as_ref(), self.source_evidence.as_ref())
    }
}

/// An operation, named by the caller's request id (its own request) or by
/// the operation id an outcome named. Exactly one is given.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct OperationRef {
    /// The caller's id of its own request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The operation id an outcome named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}

impl OperationRef {
    /// The operation, for the caller `requester`: its own request's, or the
    /// one the operation id names. Refused `invalid_request` when not
    /// exactly one of the two is given, or when the operation id is none an
    /// outcome names.
    pub fn resolve(&self, requester: &Requester) -> Result<OperationId, IdentityRefusal> {
        match (&self.request_id, &self.operation_id) {
            (Some(request_id), None) => OperationId::for_request(requester, request_id),
            (None, Some(operation_id)) => {
                OperationId::from_recorded(operation_id).ok_or_else(|| malformed("operation_id"))
            }
            _ => Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Conflicting,
            })
            .at("request_id")),
        }
    }
}

/// What one change of the family asks, before the host's rules are applied
/// to it.
#[allow(
    clippy::large_enum_variant,
    reason = "a change is built once per call and moved into the family once; boxing the \
              update would change a type every surface of the family already builds"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IdentityChangeSpec {
    /// Create 1 to 256 agents, all or nothing.
    Create(CreateAgents),
    /// Create with explicit model choices. A family that does not support
    /// selection must not interpret this as an ordinary create.
    CreateWithModels(super::CreateWithModels),
    /// Update one agent.
    Update(UpdateAgent),
    /// Archive one agent.
    Archive(AgentRef),
    /// Unarchive one archived agent.
    Unarchive(AgentRef),
    /// Remove one agent for good.
    Remove(AgentRef),
    /// Adopt one agent: release it from configuration, after which it is
    /// changed at run time and configuration no longer declares it.
    Adopt(AgentRef),
}

impl From<super::CreateWithModels> for IdentityChangeSpec {
    fn from(request: super::CreateWithModels) -> Self {
        if request.has_selection() {
            Self::CreateWithModels(request)
        } else {
            Self::Create(request.create)
        }
    }
}

impl IdentityChangeSpec {
    /// The ordinary create inputs used by the family and the surface's
    /// access checks, whether or not a model was selected.
    pub(crate) fn create_agents(&self) -> Option<&CreateAgents> {
        match self {
            Self::Create(create)
            | Self::CreateWithModels(super::CreateWithModels { create, .. }) => Some(create),
            _ => None,
        }
    }

    /// The change's stable token: `create`, `update`, `archive`,
    /// `unarchive`, `remove` or `adopt`.
    pub fn token(&self) -> &'static str {
        match self {
            Self::Create(_) | Self::CreateWithModels(_) => "create",
            Self::Update(_) => "update",
            Self::Archive(_) => "archive",
            Self::Unarchive(_) => "unarchive",
            Self::Remove(_) => "remove",
            Self::Adopt(_) => "adopt",
        }
    }

    /// The caller's id of the request, when it gave one.
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Create(create)
            | Self::CreateWithModels(super::CreateWithModels { create, .. }) => {
                create.request_id.as_deref()
            }
            Self::Update(update) => update.request_id.as_deref(),
            Self::Archive(agent)
            | Self::Unarchive(agent)
            | Self::Remove(agent)
            | Self::Adopt(agent) => agent.request_id.as_deref(),
        }
    }

    /// What the host plane adds to the request.
    pub fn envelope(&self) -> RequestEnvelope {
        match self {
            Self::Create(create)
            | Self::CreateWithModels(super::CreateWithModels { create, .. }) => create.envelope(),
            Self::Update(update) => update.envelope(),
            Self::Archive(agent)
            | Self::Unarchive(agent)
            | Self::Remove(agent)
            | Self::Adopt(agent) => agent.envelope(),
        }
    }
}

/// One change of the family: the operation it is, and what it asks.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityChangeCall {
    /// The operation: the same id and request return the same state, and
    /// another request under it is refused `operation_reused`. Made from
    /// the request's `request_id` by the requester
    /// ([`OperationId::for_request`]), or derived for a tool call that gave
    /// none ([`OperationId::for_tool_call`]).
    pub operation_id: OperationId,
    /// What it asks.
    pub change: IdentityChangeSpec,
    /// What the caller's surface says of a change of tools by that caller.
    /// Where it refuses the caller every one, the family refuses a change
    /// of tools the request names or carries; where it judges by the
    /// caller's right on the agent, the family asks the caller's view of
    /// the mob, and refuses such a change when the call has no view. The
    /// surface answers either refusal with its own.
    pub(crate) tools_by_surface: ToolsBySurface,
}

impl IdentityChangeCall {
    /// The change `change` as the operation `operation_id`, as the host's
    /// own code asks it of the family: a caller that holds the host's
    /// standing on a change of tools, since no surface stands between it
    /// and the family. A surface of this crate that serves other callers
    /// never makes a call this way: it says what it judges of its caller
    /// with `Self::from_surface`, and a source guard holds that no
    /// production line of the crate calls this constructor.
    pub fn new(operation_id: OperationId, change: IdentityChangeSpec) -> Self {
        Self::from_surface(operation_id, change, ToolsBySurface::Left)
    }

    /// The change `change` as the operation `operation_id`, from a caller
    /// whose surface says `tools` of a change of tools by it. Every surface
    /// of this crate makes its calls here, so none judges nothing of its
    /// caller by forgetting to say what it judges.
    pub(crate) fn from_surface(
        operation_id: OperationId,
        change: IdentityChangeSpec,
        tools: ToolsBySurface,
    ) -> Self {
        Self {
            operation_id,
            change,
            tools_by_surface: tools,
        }
    }

    /// A host create with an optional model per agent. Like every other
    /// change, the family judges the request before it can be committed.
    pub fn create_with_models(operation_id: OperationId, request: super::CreateWithModels) -> Self {
        Self::from_surface(operation_id, request.into(), ToolsBySurface::Left)
    }
}

/// A withdrawal of a change whose decision is still held: by its requester,
/// or by the host. On the wire it is an [`OperationRef`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WithdrawRequest {
    /// The operation whose held decision is withdrawn.
    pub operation_id: OperationId,
}

impl WithdrawRequest {
    /// A withdrawal of the operation `operation_id`.
    pub fn new(operation_id: OperationId) -> Self {
        Self { operation_id }
    }
}

/// A withdrawn change: its decision ended, and nothing was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Withdrawn {
    /// The operation.
    pub operation_id: OperationId,
    /// The decision that ended.
    pub decision_id: String,
}

impl Withdrawn {
    /// The withdrawal of the decision `decision_id` of `operation_id`.
    pub fn new(operation_id: OperationId, decision_id: impl Into<String>) -> Self {
        Self {
            operation_id,
            decision_id: decision_id.into(),
        }
    }
}

/// The host's hold of the mob's changes of agents, or its release. While
/// held, every change is refused the retryable `changes_held` and nothing
/// of it is written. Not durable: a host that holds changes holds them
/// again at its next start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ChangesHoldRequest {
    /// Whether changes are held.
    pub held: bool,
    /// Why, for the host's own record.
    #[serde(default)]
    pub reason: Option<String>,
}

impl ChangesHoldRequest {
    /// A hold of the mob's changes when `held`, a release otherwise.
    pub fn new(held: bool) -> Self {
        Self { held, reason: None }
    }
}

/// Whether the mob's changes of agents are held now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ChangesHold {
    /// Whether changes are held.
    pub held: bool,
}

impl ChangesHold {
    /// The hold's state.
    pub fn new(held: bool) -> Self {
        Self { held }
    }
}

/// The host's settle of one agent's preparation, as every surface writes
/// it. An agent of a profile its host prepares
/// (`preparation.<profile>.mode: "required"` in the launch's policy) is
/// committed pending its preparation: it has no member, runs nothing and
/// wakes nothing. Once the host has prepared what the agent needs, its
/// operator settles the preparation: the agent is seated dormant, and its
/// first message, if it has one, runs once. A host that gives up on an
/// agent it cannot prepare removes it instead, which retires its name like
/// any removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SettlePreparation {
    /// The caller's id of the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The agent whose preparation the host has carried out.
    pub name: String,
}

impl SettlePreparation {
    /// The settle of `name`'s preparation.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            request_id: None,
            name: name.into(),
        }
    }
}

/// One settle of the family: the operation it is, and the agent it
/// settles.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SettlePreparationCall {
    /// The operation: the same id and agent return the same state, and
    /// another request under it is refused `operation_reused`. Made from
    /// the request's `request_id` by the requester
    /// ([`OperationId::for_request`]).
    pub operation_id: OperationId,
    /// The agent whose preparation is settled.
    pub name: String,
}

impl SettlePreparationCall {
    /// The settle of `name`'s preparation as the operation `operation_id`.
    pub fn new(operation_id: OperationId, name: impl Into<String>) -> Self {
        Self {
            operation_id,
            name: name.into(),
        }
    }
}

/// A page of the mob's agents: which ones, and after which name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ListAgents {
    /// Only agents of this profile.
    #[serde(default)]
    pub profile: Option<String>,
    /// Whether archived agents are listed too.
    #[serde(default)]
    pub include_archived: bool,
    /// The name to list after: the previous page's `next`.
    #[serde(default)]
    pub after: Option<String>,
}

/// One agent, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct GetAgent {
    /// The agent.
    pub name: String,
}

impl GetAgent {
    /// The agent `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// A page of what the caller may name in a create or an update: the mob's
/// profiles, and the agents it may list as peers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReadDirectory {
    /// Only entries whose name or display name contains this text.
    #[serde(default)]
    pub query: Option<String>,
    /// The name to list after: the previous page's `next`.
    #[serde(default)]
    pub after: Option<String>,
}

/// One read of the family.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IdentityRead {
    /// A page of the mob's agents.
    List(ListAgents),
    /// One agent.
    Get(GetAgent),
    /// The state of one operation ([`OperationRef::resolve`]).
    Operation(OperationId),
    /// What the caller may name in a create or an update.
    Directory(ReadDirectory),
    /// The outcome and the rendering a change would get; nothing is held
    /// and nothing is written.
    Plan(Box<IdentityChangeCall>),
    /// The tool units of an agent, or of a profile alone: what is stored,
    /// what the next build mounts, what is mounted now and whether it can
    /// be used ([`ToolsPage`]).
    Tools(ReadTools),
}

/// The answer of one read of the family.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IdentityReadAnswer {
    /// A page of the mob's agents.
    List(AgentPage),
    /// One agent.
    Get(Box<AgentRecord>),
    /// The state of one operation.
    Operation(OperationState),
    /// What the caller may name.
    Directory(DirectoryPage),
    /// The plan of a change.
    Plan(Box<ChangePlan>),
    /// The tool units of an agent or of a profile.
    Tools(Box<ToolsPage>),
    /// The plan of a change of an agent's tools that touches no change
    /// class: the answer of a plan read ([`IdentityRead::Plan`]) of such a
    /// change, in place of [`Self::Plan`].
    ToolsPlan(Box<ToolsChangePlan>),
}

/// A page of the mob's agents, in one stable order that `after` continues.
/// The order is the mob's own order of its agents, not an alphabetical one
/// for every name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AgentPage {
    /// The agents.
    pub agents: Vec<AgentSummary>,
    /// The name to read the next page after; `None` on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// One agent as a list names it. Every agent of the mob is listed the same
/// way, whoever asked for it and by whatever route it came to exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AgentSummary {
    /// Its name.
    pub name: String,
    /// Its display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Optional Console section. This value is never a label or a policy input.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presentation_group: Option<String>,
    /// Its profile, which gives its model, tools and skills.
    pub profile: String,
    /// The digest of its spec: Core's digest of the spec in its row form,
    /// the one spec digest every surface shows, and what a change names as
    /// the spec it read.
    pub spec_digest: Sha256Digest,
    /// Its spec revision, when its record counts one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec_revision: Option<u64>,
    /// Whether it is archived.
    pub archived: bool,
    /// Where its member stands.
    pub readiness: AgentReadiness,
    /// How, when and at whose request it came to exist, when its record
    /// says. Recorded and shown; never read for a decision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance: Option<AgentProvenance>,
    /// The operations open for it: the create of an agent that waits for
    /// its host's preparation, until the host settles it, and each change
    /// of it that is held for a person's decision or approved and not yet
    /// carried out. Absent on the wire when nothing is open. Each is read
    /// from the record that owns it at the read (the agent's record, the
    /// decision rows); nothing keeps a copy. An operation id tells who
    /// asked (its text carries the requester's kind and a digest of its
    /// id), so it is for the host plane: an answer an agent reads leaves
    /// this empty, and a surface names a caller the operations that caller
    /// may read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub open_operations: Vec<OperationId>,
    /// Who reaches it, when that is not the default: `internal_only`. An
    /// addressable agent says nothing. What a create and an update set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addressability: Option<AgentAddressability>,
    /// How it runs, when its record says so: `autonomous_host` or
    /// `turn_driven`. An agent that runs as its profile says says nothing.
    /// What a create and an update set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_mode_override: Option<MobRuntimeMode>,
    /// Whether the host's roster lists this name while the agent is served
    /// from its record: the roster's entry is not applied. Written only
    /// when it is so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub roster_listing_superseded: bool,
}

impl AgentSummary {
    /// The agent `name` of `profile`, at the spec whose digest is
    /// `spec_digest`, with its member standing at `readiness`: not
    /// archived, with nothing else said of it.
    pub fn new(
        name: impl Into<String>,
        profile: impl Into<String>,
        spec_digest: Sha256Digest,
        readiness: AgentReadiness,
    ) -> Self {
        Self {
            name: name.into(),
            display_name: None,
            presentation_group: None,
            profile: profile.into(),
            spec_digest,
            spec_revision: None,
            archived: false,
            readiness,
            provenance: None,
            open_operations: Vec::new(),
            addressability: None,
            runtime_mode_override: None,
            roster_listing_superseded: false,
        }
    }
}

/// Where an agent's member stands. Advisory: a client tolerates a value it
/// does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentReadiness {
    /// Seated and dormant: nothing is loaded, and its next delivery wakes
    /// it.
    Dormant,
    /// Live: its conversation is loaded.
    Live,
    /// Its member's restore failed: it serves nothing until repaired.
    Broken,
    /// Something is still being prepared for it: it has no member yet.
    PreparationPending,
    /// Its member is stopping.
    Retiring,
    /// No member holds it: it is archived, or its seat is owed.
    Unseated,
}

/// How, when and at whose request an agent came to exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AgentProvenance {
    /// How it entered. Advisory.
    pub entered: AgentEntered,
    /// The kind of requester that asked.
    pub requester_kind: RequesterKind,
    /// Who asked: an agent's name, a host surface, or a human's principal
    /// key.
    pub requester: String,
    /// When, in UNIX milliseconds.
    pub at_ms: u64,
    /// The consent it committed under. Advisory.
    pub consent: ConsentSummary,
}

impl AgentProvenance {
    /// How (`entered`), at whose request (`requester_kind`, `requester`),
    /// when (`at_ms`) and under what consent an agent came to exist.
    pub fn new(
        entered: AgentEntered,
        requester_kind: RequesterKind,
        requester: impl Into<String>,
        at_ms: u64,
        consent: ConsentSummary,
    ) -> Self {
        Self {
            entered,
            requester_kind,
            requester: requester.into(),
            at_ms,
            consent,
        }
    }
}

/// How an agent's record entered. Advisory: a client tolerates a value it
/// does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentEntered {
    /// A create.
    Created,
    /// An adoption.
    Adopted,
    /// A host operator's import.
    Imported,
}

/// The consent a change committed under, in summary. Advisory: a client
/// tolerates a value it does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConsentSummary {
    /// The host's rule allowed it.
    Allowed,
    /// The host's rule allowed it and notified an approver.
    Notified,
    /// A person decided it.
    Decided,
    /// Consent decided outside, carried by a host operator's import.
    Imported,
}

/// One agent in full: what a list says of it, and the rest of what a
/// create or an update may set, under the names they set it by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AgentRecord {
    /// What a list says of it; its members are members of the record.
    #[serde(flatten)]
    pub agent: AgentSummary,
    /// Its instructions.
    pub instructions: Vec<String>,
    /// Its context.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    /// Its labels.
    pub labels: BTreeMap<String, String>,
    /// The peers its changes listed, by name.
    pub peers: Vec<String>,
    /// Its tool overrides, as its record holds them: the stored
    /// configuration, which its next build applies, and no statement of
    /// what it has mounted now. Absent for an agent that follows its
    /// profile in every family. The record's `spec_digest` and
    /// `spec_revision` cover them; the digest of the row a send is checked
    /// against does not, so a change of them alone is not seen there.
    #[serde(skip_serializing_if = "AgentToolOverrides::is_inherit")]
    pub tool_overrides: AgentToolOverrides,
    /// Core's record of a release still owed after a model or tool edit.
    /// False means no release is owed, with no assertion about what is running.
    /// Omitted for a family or agent without a store-owned row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_release_owed: Option<bool>,
}

impl AgentRecord {
    /// The record of `agent`, with no instructions, context, labels, peers
    /// or tool overrides yet.
    pub fn new(agent: AgentSummary) -> Self {
        Self {
            agent,
            instructions: Vec::new(),
            context: None,
            labels: BTreeMap::new(),
            peers: Vec::new(),
            tool_overrides: AgentToolOverrides::default(),
            build_release_owed: None,
        }
    }
}

/// The state of one operation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OperationState {
    /// The operation's outcome: committed, pending or refused.
    Outcome(IdentityOutcome),
    /// No change committed under the operation and no decision is held for
    /// it: it was never asked or was refused, and asking it commits it at
    /// most once.
    Unknown,
}

/// A page of what the caller may name in a create or an update.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct DirectoryPage {
    /// Who the caller is for the host's rules: what a rule's `requester`
    /// selects the caller by. `None` from a family that does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requester: Option<DirectoryRequester>,
    /// The mob's profiles, each with whether the caller may create an agent
    /// of it.
    pub profiles: Vec<DirectoryProfile>,
    /// The agents, each with whether the caller may list it as a peer.
    pub peers: Vec<DirectoryPeer>,
    /// The name to read the next page after; `None` on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// One profile of the directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct DirectoryProfile {
    /// The profile.
    pub profile: String,
    /// Whether the caller may create an agent of it. Written flat on the
    /// entry: `verdict`, with `lines` or `reason` beside it.
    #[serde(flatten)]
    pub verdict: DirectoryVerdict,
    /// Why the caller may not create an agent of it, on an entry whose
    /// verdict is `not_allowed`: written flat beside the verdict, as
    /// `cause`. `None` on every other entry, and from a family that does
    /// not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<DirectoryCause>,
}

impl DirectoryProfile {
    /// The profile `profile`, with what the host's rules give the caller
    /// for it.
    pub fn new(profile: impl Into<String>, verdict: DirectoryVerdict) -> Self {
        Self {
            profile: profile.into(),
            verdict,
            cause: None,
        }
    }

    /// The profile `profile`, of which the host's rules refuse the caller
    /// a new agent for `cause`.
    pub fn not_allowed(profile: impl Into<String>, cause: DirectoryCause) -> Self {
        Self {
            profile: profile.into(),
            verdict: DirectoryVerdict::NotAllowed { reason: None },
            cause: Some(cause),
        }
    }
}

/// One agent of the directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct DirectoryPeer {
    /// Its name.
    pub name: String,
    /// Its display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Its profile.
    pub profile: String,
    /// Whether the caller may list it as a peer. Written flat on the
    /// entry: `verdict`, with `lines` or `reason` beside it.
    #[serde(flatten)]
    pub verdict: DirectoryVerdict,
    /// Whether the host's roster lists this name while the agent is served
    /// from its record: the roster's entry is not applied. Written only
    /// when it is so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub roster_listing_superseded: bool,
}

impl DirectoryPeer {
    /// The agent `name` of `profile`, with what the host's rules give the
    /// caller for it as a peer.
    pub fn new(
        name: impl Into<String>,
        profile: impl Into<String>,
        verdict: DirectoryVerdict,
    ) -> Self {
        Self {
            name: name.into(),
            display_name: None,
            profile: profile.into(),
            verdict,
            roster_listing_superseded: false,
        }
    }
}

/// What the host's rules give one entry of the directory. An entry
/// writes it flat: `"verdict": "allowed"`, `"verdict": "needs_decision"`
/// with `lines`, or `"verdict": "not_allowed"` with `reason` when the
/// host's rule gives one. A profile's entry that is not allowed says why
/// beside it, as `cause` ([`DirectoryCause`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DirectoryVerdict {
    /// Allowed at once.
    Allowed,
    /// Allowed under a decision, which is presented with these lines.
    NeedsDecision {
        /// The lines the decision shows.
        lines: Vec<String>,
    },
    /// Not allowed.
    NotAllowed {
        /// Why, in the rule's words when it gives a reason.
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// Why the host's rules refuse the caller a new agent of a profile: the
/// `cause` of a profile's entry whose verdict is `not_allowed`. It says
/// which part of the rules answered for an unlisted name without authority
/// labels. It names no rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DirectoryCause {
    /// No rule covers this caller and profile for a create with an unlisted
    /// name and no authority labels, so the default denies that request.
    NoRule,
    /// A rule that governs the create for this caller denies it.
    RuleDenies,
    /// A rule or the default requires a person for this create, but the
    /// policy cannot identify one for this caller.
    ApprovalUnavailable,
    /// The launch gives no identity creation policy, or a disabled one: no
    /// agent is created at run time, whoever asks.
    NoPolicy,
}

/// Who the caller of a directory read is for the host's rules: the kind a
/// rule's `requester` selects by and, for the host, its surface. It names
/// neither the agent nor the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct DirectoryRequester {
    /// The caller's kind.
    pub kind: RequesterKind,
    /// The host's surface (`rpc` for the stdio gateway's host, `console`
    /// for the Console); `None` for an agent and for a person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
}

impl DirectoryRequester {
    /// `requester` as a directory page names it.
    pub fn of(requester: &Requester) -> Self {
        Self {
            kind: requester.kind(),
            surface: requester.surface().map(str::to_owned),
        }
    }
}

/// The plan of a change: the outcome and the rendering it would get.
/// Nothing is held and nothing is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ChangePlan {
    /// The outcome the host's rules give it: `allow`, `notify` or
    /// `require_approval`. A change they deny is refused, not planned.
    pub outcome: ApprovalKind,
    /// The change class whose rule decided.
    pub change: ChangeClass,
    /// Who decides, or is notified, when the outcome names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approver_id: Option<String>,
    /// The decision's timeout, in milliseconds.
    pub timeout_ms: u64,
    /// The digest of the normalized request.
    pub request_digest: Sha256Digest,
    /// The digest of the rendering: what a decision would bind.
    pub subject_digest: Sha256Digest,
    /// The canonical rendering a decider would be shown, whole.
    pub rendering: String,
    /// Whether the host's roster lists the agent the change names while
    /// the agent is served from its record: the roster's entry is not
    /// applied, so the change is of the record alone. Written only when it
    /// is so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub roster_listing_superseded: bool,
    /// The schedules that target the agent and that the change would take
    /// with it: paused by an archive, resumed by an unarchive, ended by a
    /// removal. Present on the plan of those three changes, on a launch
    /// whose family is given its schedules. It is what the schedules are
    /// when the plan is made, and no part of the rendering.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedules: Option<SchedulesFollowed>,
    /// What the host's rules for a change of tools gave by themselves,
    /// where the change changes an agent's tools beside the change classes
    /// it touches: the strictest of their outcomes. `outcome` is the
    /// stricter of that and of what the classes' rules give, and `change`
    /// names the class as it does without the tools. Absent for a change
    /// that changes no tools.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools_outcome: Option<ApprovalKind>,
}

impl ChangePlan {
    /// The plan of a change: the outcome the rules give it, the change
    /// class that decided, the decision's timeout, the digests of the
    /// request and of its rendering, and the rendering.
    pub fn new(
        outcome: ApprovalKind,
        change: ChangeClass,
        timeout_ms: u64,
        request_digest: Sha256Digest,
        subject_digest: Sha256Digest,
        rendering: impl Into<String>,
    ) -> Self {
        Self {
            outcome,
            change,
            approver_id: None,
            timeout_ms,
            request_digest,
            subject_digest,
            rendering: rendering.into(),
            roster_listing_superseded: false,
            schedules: None,
            tools_outcome: None,
        }
    }

    /// The plan for a caller that is told what the change would do to the
    /// agent's schedules and how many they are, and is not given their
    /// list ([`SchedulesFollowed::without_list`]).
    #[must_use]
    pub(crate) fn without_schedule_list(mut self) -> Self {
        self.schedules = self.schedules.take().map(SchedulesFollowed::without_list);
        self
    }
}

/// The plan of a change of an agent's tools that touches no change class
/// (an update that names tool overrides and nothing else): the outcome the
/// host's rules for a change of tools give it and the rendering it would
/// get. Nothing is held and nothing is written. It is the plan of such a
/// change in place of a [`ChangePlan`], which names the change class whose
/// rule decided: no class decided here. On the wire it has the members of
/// a [`ChangePlan`], and its `change` is the word
/// [`TOOLS_CHANGE_WORD`](super::TOOLS_CHANGE_WORD), which is no change
/// class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ToolsChangePlan {
    /// The outcome the host's rules for a change of tools give it:
    /// `allow`, `notify` or `require_approval`. A change they deny is
    /// refused, not planned.
    pub outcome: ApprovalKind,
    /// What the plan is of: the word for a change of tools.
    change: &'static str,
    /// Who decides, or is notified, when the outcome names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approver_id: Option<String>,
    /// The decision's timeout, in milliseconds.
    pub timeout_ms: u64,
    /// The digest of the normalized request.
    pub request_digest: Sha256Digest,
    /// The digest of the rendering: what a decision would bind.
    pub subject_digest: Sha256Digest,
    /// The canonical rendering a decider would be shown, whole.
    pub rendering: String,
    /// Whether the host's roster lists the agent the change names while
    /// the agent is served from its record
    /// ([`ChangePlan::roster_listing_superseded`]). Written only when it
    /// is so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub roster_listing_superseded: bool,
}

impl ToolsChangePlan {
    /// The plan of a change of an agent's tools alone.
    pub(crate) fn new(
        outcome: ApprovalKind,
        approver_id: Option<String>,
        timeout_ms: u64,
        request_digest: Sha256Digest,
        subject_digest: Sha256Digest,
        rendering: String,
        roster_listing_superseded: bool,
    ) -> Self {
        Self {
            outcome,
            change: super::refusal::TOOLS_CHANGE_WORD,
            approver_id,
            timeout_ms,
            request_digest,
            subject_digest,
            rendering,
            roster_listing_superseded,
        }
    }
}

/// The family: what every surface calls. Each method takes the mob as a
/// typed argument and the requester as the transport attributed it; no
/// method reads who asks from a request.
#[async_trait]
pub trait IdentityFamily: Send + Sync {
    /// One change: a create, an update, an archive, an unarchive, a removal
    /// or an adoption. Answers the typed outcome; a refusal is an outcome.
    async fn change(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        call: IdentityChangeCall,
    ) -> IdentityOutcome;

    /// Withdraw a change whose decision is still held. Refused
    /// `decision_not_found` when none is held for the operation, and for an
    /// operation that is another requester's, whatever became of its
    /// decision: a requester that is not the host's operator withdraws a
    /// change whose operation is its own and is told nothing of another's,
    /// so a family asks whose the operation is, by its id, before it reads
    /// anything of its decision. A person a host named as the proposer of
    /// its change is not that operation's requester.
    async fn withdraw(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: WithdrawRequest,
    ) -> Result<Withdrawn, IdentityRefusal>;

    /// Hold or release the mob's changes of agents. The host's alone.
    async fn changes_hold(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: ChangesHoldRequest,
    ) -> Result<ChangesHold, IdentityRefusal>;

    /// Settle the preparation of one agent that awaits it: the agent is
    /// seated dormant, and its first message, if it has one, runs once. The
    /// host's operator's alone. Answers the typed outcome of a change
    /// (`done`, with the agent `committed` and its `seat`); a refusal is an
    /// outcome: `preparation_not_pending` for an agent that awaits none,
    /// `identity_unknown` for a name no agent holds. A family that settles
    /// no preparation refuses it `unsupported`.
    async fn settle_preparation(
        &self,
        _mob: &MobHandle,
        _requester: &ChangeRequester,
        _call: SettlePreparationCall,
    ) -> IdentityOutcome {
        IdentityOutcome::refused(IdentityRefusalKind::Unsupported {
            feature: "the settle of an agent's preparation".to_owned(),
        })
    }

    /// Read one agent with its configured model. The default retains the
    /// family's existing read without claiming any model facts.
    async fn get_with_model(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: GetAgent,
    ) -> Result<super::AgentWithModel, IdentityRefusal> {
        match self
            .read(mob, requester, IdentityRead::Get(request))
            .await?
        {
            IdentityReadAnswer::Get(record) => Ok(super::AgentWithModel {
                record,
                selection: None,
            }),
            _ => Err(IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                feature: "reading this agent's record".to_owned(),
            })),
        }
    }

    /// Read the ordinary directory and the choices this caller may make.
    /// The default offers no choices beyond the original family contract.
    async fn directory_with_models(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: ReadDirectory,
    ) -> Result<super::DirectoryWithModels, IdentityRefusal> {
        match self
            .read(mob, requester, IdentityRead::Directory(request))
            .await?
        {
            IdentityReadAnswer::Directory(page) => Ok(page.into()),
            _ => Err(IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                feature: "reading the agent directory".to_owned(),
            })),
        }
    }

    /// One read. It never wakes an agent.
    async fn read(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        read: IdentityRead,
    ) -> Result<IdentityReadAnswer, IdentityRefusal>;
}
