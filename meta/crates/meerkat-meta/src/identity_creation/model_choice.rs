//! Model selection on a create or update. A model identifier is a request, not
//! authority to use that model. In particular the model catalogue is not
//! the list of choices a host offers for a profile.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ChangeClass, CreateAgents, IdentityRefusal, IdentityRefusalKind, RequestProblem};

/// Position in the submitted batch, never in the normalized name order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SubmittedAgent(usize);

/// A create request beside its optional, per-agent choices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateWithModels {
    pub(crate) create: CreateAgents,
    models: BTreeMap<SubmittedAgent, AgentModelChoice>,
}

impl CreateWithModels {
    /// The create as written, minus the optional model of each agent. All
    /// other members still go through the family's closed request parser.
    pub fn parse(mut params: Value) -> Result<Self, IdentityRefusal> {
        let mut models = BTreeMap::new();
        if let Some(agents) = params.get_mut("agents").and_then(Value::as_array_mut) {
            for (index, agent) in agents.iter_mut().enumerate() {
                if let Some(value) = agent
                    .as_object_mut()
                    .and_then(|entry| entry.remove("model"))
                {
                    let Value::String(id) = value else {
                        return Err(malformed(index));
                    };
                    let choice = AgentModelChoice::try_from(id).map_err(|_| malformed(index))?;
                    models.insert(SubmittedAgent(index), choice);
                }
            }
        }
        let create = serde_json::from_value(params).map_err(|error| {
            IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Malformed,
            })
            .with_detail(format!("The request is malformed: {error}."))
        })?;
        Ok(Self { create, models })
    }

    pub(super) fn has_selection(&self) -> bool {
        !self.models.is_empty()
    }

    /// The agents, in request order, paired with their choices. A missing
    /// choice always follows the agent's profile.
    pub fn agents(&self) -> impl Iterator<Item = (&super::AgentSpec, Option<&AgentModelChoice>)> {
        self.create
            .agents
            .iter()
            .enumerate()
            .map(|(index, agent)| (agent, self.models.get(&SubmittedAgent(index))))
    }
}

/// A model requested for one agent. An absent choice follows the
/// profile. An empty or noncanonical id never means inheritance.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct AgentModelChoice(String);

impl AgentModelChoice {
    /// The exact model id, not an alias for a profile or provider.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AgentModelChoice {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if id.is_empty() || id.trim() != id || id.chars().any(char::is_control) {
            return Err("a model must be a nonempty id without padding or control characters");
        }
        Ok(Self(id))
    }
}

/// A change to one agent's model. A missing change keeps the current choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentModelChange {
    /// Pin the exact model offered for this agent's current profile.
    Select {
        /// The selected model.
        model: AgentModelChoice,
    },
    /// Remove the pin and follow the profile.
    ProfileDefault,
}

impl AgentModelChange {
    pub(super) fn requested(
        model: Option<&AgentModelChoice>,
        clear: bool,
    ) -> Result<Option<Self>, IdentityRefusal> {
        match (model, clear) {
            (None, false) => Ok(None),
            (None, true) => Ok(Some(Self::ProfileDefault)),
            (Some(model), false) => Ok(Some(Self::Select {
                model: model.clone(),
            })),
            (Some(_), true) => Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Conflicting,
            })
            .at("set.clear_model")),
        }
    }

    /// Member grants name profiles and tools only. They do not authorize
    /// an agent to replace another member's model on a retained session.
    pub(super) fn check_offer(
        &self,
        policy: &super::IdentityCreationPolicy,
        requester: &super::Requester,
        name: &str,
    ) -> Result<(), IdentityRefusal> {
        if requester.agent_identity().is_some() {
            return Err(IdentityRefusal::new(IdentityRefusalKind::ChangeDenied {
                change: ChangeClass::Capability,
            })
            .at(match self {
                Self::Select { .. } => "set.model",
                Self::ProfileDefault => "set.clear_model",
            })
            .with_detail("An agent's grant does not authorize changing another agent's model."));
        }
        if let Self::Select { model } = self
            && !policy.model_choices(name).contains(model)
        {
            return Err(update_denied(false));
        }
        Ok(())
    }

    pub(super) fn apply(
        &self,
        mut spec: meerkat_mob::CreatedIdentitySpec,
    ) -> meerkat_mob::CreatedIdentitySpec {
        match self {
            Self::Select { model } => spec.with_model_override(model.as_str()),
            Self::ProfileDefault => {
                spec.clear_model_override();
                spec
            }
        }
    }
}

/// Explicit null is neither a selection nor a reset. Only omission means unchanged.
pub(super) fn present_model<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AgentModelChoice>, D::Error> {
    AgentModelChoice::deserialize(deserializer).map(Some)
}

/// What the profile declares and what can be chosen instead. No model
/// here asserts that a session has been created or is using that model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ProfileModelChoices {
    /// Absent when the profile's model is not known to this read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The choices the host offers for this creation, excluding inheritance.
    pub model_choices: Vec<AgentModelChoice>,
}

/// An identity's declared model, distinguished from a model in use by a
/// live session. When there is no override the profile supplies the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AgentModelSelection {
    /// The configured model when one is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The current profile default, independent of any per-agent choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_model: Option<String>,
    /// Offered overrides on a supported update. A plan judges the actual change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_choices: Option<Vec<AgentModelChoice>>,
    /// Present only for an explicit choice on the agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_override: Option<AgentModelChoice>,
}

/// One authorized record and the model configured on the very same spec.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AgentWithModel {
    /// The ordinary identity read, with its usual visibility filters.
    #[serde(flatten)]
    pub record: Box<super::AgentRecord>,
    /// A family that has no model information omits it.
    #[serde(flatten)]
    pub selection: Option<AgentModelSelection>,
}

/// A profile in a directory with the choices offered to this requester.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ProfileWithModels {
    /// The profile and its ordinary create verdict.
    #[serde(flatten)]
    pub entry: super::DirectoryProfile,
    /// Absent for families that do not implement model selection.
    #[serde(flatten)]
    pub models: Option<ProfileModelChoices>,
}

/// A page of the same directory, with model information where available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct DirectoryWithModels {
    /// The caller kind and host surface the directory judged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requester: Option<super::DirectoryRequester>,
    /// Profiles and their model choices, on the first page only.
    pub profiles: Vec<ProfileWithModels>,
    /// The visible peers as in the original directory.
    pub peers: Vec<super::DirectoryPeer>,
    /// Continuation of the peer listing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

impl From<super::DirectoryPage> for DirectoryWithModels {
    fn from(page: super::DirectoryPage) -> Self {
        Self {
            requester: page.requester,
            profiles: page
                .profiles
                .into_iter()
                .map(|entry| ProfileWithModels {
                    entry,
                    models: None,
                })
                .collect(),
            peers: page.peers,
            next: page.next,
        }
    }
}

/// Inputs of the member builder, not a second model policy. Resolve the
/// profile afresh for a held request: a realm profile can have changed.
#[derive(Clone, Default)]
pub(super) struct MemberModels {
    pub(super) config: Option<std::sync::Arc<meerkat::Config>>,
    pub(super) realm_profiles: Option<std::sync::Arc<dyn meerkat_mob::RealmProfileStore>>,
}

impl MemberModels {
    pub(super) async fn profile(
        &self,
        mob: &meerkat_mob::MobHandle,
        name: &str,
    ) -> Option<meerkat_mob::Profile> {
        match mob
            .definition()
            .resolve_profile(&name.into(), self.realm_profiles.as_ref())
            .await
        {
            Ok(profile) => Some(profile),
            Err(error) => {
                tracing::warn!(profile = name, %error, "cannot resolve the identity's model profile");
                None
            }
        }
    }

    /// A single judgment or directory read shares its builder view. Do
    /// not assemble the registry for inheritance or a denied profile.
    pub(super) fn on<'a>(&'a self, mob: &'a meerkat_mob::MobHandle) -> ModelRead<'a> {
        ModelRead {
            members: self,
            mob,
            registry: Default::default(),
        }
    }

    /// Only after normal create judgment (including the caller, labels,
    /// tools and peer edges). Normalize by name, not sorted position.
    pub(super) async fn bind(
        &self,
        mob: &meerkat_mob::MobHandle,
        policy: &super::IdentityCreationPolicy,
        create: &CreateWithModels,
        request: &mut super::IdentityRequest,
    ) -> Result<(), IdentityRefusal> {
        let read = self.on(mob);
        for (index, (agent, choice)) in create.agents().enumerate() {
            let Some(model) = choice else { continue };
            read.check(policy, &agent.profile, model, index).await?;
            request.consequences.insert(super::Consequence {
                identity: agent.name.clone(),
                effect: super::ConsequenceEffect::ModelSelection {
                    model: model.clone(),
                    submitted_at: Some(u8::try_from(index).map_err(|_| malformed(index))?),
                },
            });
        }
        super::request::request_within_body_limit(request)
    }

    pub(super) async fn recheck(
        &self,
        mob: &meerkat_mob::MobHandle,
        policy: &super::IdentityCreationPolicy,
        request: &super::IdentityRequest,
    ) -> Result<(), IdentityRefusal> {
        let read = self.on(mob);
        for consequence in &request.consequences {
            let super::ConsequenceEffect::ModelSelection {
                model,
                submitted_at,
            } = &consequence.effect
            else {
                continue;
            };
            let name = consequence.identity.as_str();
            let super::RequestAction::Create { identities } = &request.action else {
                return Err(malformed(0));
            };
            let Some((index, agent)) = identities
                .iter()
                .enumerate()
                .find(|(_, agent)| agent.spec.identity.as_str() == name)
            else {
                return Err(malformed(0));
            };
            let field_index = submitted_at.map_or(index, usize::from);
            read.check(policy, agent.spec.profile.as_str(), model, field_index)
                .await?;
        }
        Ok(())
    }
}

pub(super) struct ModelRead<'a> {
    members: &'a MemberModels,
    mob: &'a meerkat_mob::MobHandle,
    registry: std::sync::OnceLock<Option<meerkat_core::ModelRegistry>>,
}

impl ModelRead<'_> {
    fn compatible(&self, profile: &meerkat_mob::Profile, model: &AgentModelChoice) -> bool {
        let Some(config) = self.members.config.as_deref() else {
            return false;
        };
        let Some(registry) = self
            .registry
            .get_or_init(|| {
                crate::mob_handle_runtime::member_model_registry(
                    Some(config),
                    self.mob.definition(),
                )
            })
            .as_ref()
        else {
            return false;
        };
        same_route(registry, profile, model.as_str())
            && profile.auth_binding.as_ref().is_none_or(|binding| {
                registry.entry(model.as_str()).is_some_and(|entry| {
                    meerkat_core::resolve_auth_binding_or_default_for_provider(
                        config,
                        entry.provider,
                        Some(binding),
                        None,
                        false,
                    )
                    .is_ok()
                })
            })
    }

    /// Filter only the host's own list. A compatible registry entry is a
    /// necessary build fact, never permission to add an entry to that list.
    pub(super) async fn choices(
        &self,
        name: &str,
        offered: &[AgentModelChoice],
    ) -> ProfileModelChoices {
        let Some(profile) = self.members.profile(self.mob, name).await else {
            return ProfileModelChoices {
                model: None,
                model_choices: Vec::new(),
            };
        };
        let model_choices = offered
            .iter()
            .filter(|model| self.compatible(&profile, model))
            .cloned()
            .collect();
        ProfileModelChoices {
            model: Some(profile.model).filter(|model| !model.is_empty()),
            model_choices,
        }
    }

    /// Check the same builder route for a new request and a held one.
    pub(super) async fn check_update(
        &self,
        name: &str,
        change: &AgentModelChange,
    ) -> Result<(), IdentityRefusal> {
        let profile = self.members.profile(self.mob, name).await;
        let allowed = match (profile, change) {
            (Some(profile), AgentModelChange::Select { model }) => self.compatible(&profile, model),
            (Some(profile), AgentModelChange::ProfileDefault) => {
                AgentModelChoice::try_from(profile.model.clone())
                    .is_ok_and(|model| self.compatible(&profile, &model))
            }
            (None, _) => false,
        };
        if allowed {
            Ok(())
        } else {
            Err(update_denied(matches!(
                change,
                AgentModelChange::ProfileDefault
            )))
        }
    }

    async fn check(
        &self,
        policy: &super::IdentityCreationPolicy,
        name: &str,
        model: &AgentModelChoice,
        index: usize,
    ) -> Result<(), IdentityRefusal> {
        if policy.model_choices(name).contains(model)
            && let Some(profile) = self.members.profile(self.mob, name).await
            && self.compatible(&profile, model)
        {
            return Ok(());
        }
        Err(denied(index))
    }
}

/// Never cross the configured provider or the server behind a self-hosted
/// alias. No fallback, default or model-name heuristic resolves a route.
fn same_route(
    registry: &meerkat_core::ModelRegistry,
    profile: &meerkat_mob::Profile,
    model: &str,
) -> bool {
    let Some(base) = registry.entry(&profile.model) else {
        return false;
    };
    let Some(selected) = registry.entry_for_provider(base.provider, model) else {
        return false;
    };
    let server = base
        .self_hosted
        .as_ref()
        .map(|server| server.server_id.as_str());
    profile
        .provider
        .is_none_or(|provider| provider == base.provider)
        && profile
            .self_hosted_server_id
            .as_deref()
            .is_none_or(|id| Some(id) == server)
        && server
            == selected
                .self_hosted
                .as_ref()
                .map(|server| server.server_id.as_str())
}

impl super::IdentityRequest {
    /// The explicit model choices approved with this request, by identity.
    pub fn selected_models(&self) -> impl Iterator<Item = (&str, &AgentModelChoice)> {
        self.consequences
            .iter()
            .filter_map(|consequence| match &consequence.effect {
                super::ConsequenceEffect::ModelSelection { model, .. } => {
                    Some((consequence.identity.as_str(), model))
                }
                _ => None,
            })
    }
}

pub(super) fn update_denied(clear: bool) -> IdentityRefusal {
    let refusal = IdentityRefusal::new(IdentityRefusalKind::ChangeDenied {
        change: ChangeClass::Capability,
    });
    if clear {
        refusal
            .at("set.clear_model")
            .with_detail("The profile's default model is unavailable for this agent.")
    } else {
        refusal
            .at("set.model")
            .with_detail("The host does not offer this model for this agent's profile.")
    }
}

pub(crate) fn denied(index: usize) -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::ChangeDenied {
        change: ChangeClass::Create,
    })
    .at(format!("agents[{index}].model"))
    .with_detail("The host does not offer this model for a new agent of this profile.")
}

pub(crate) fn malformed(index: usize) -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
        problem: RequestProblem::Malformed,
    })
    .at(format!("agents[{index}].model"))
    .with_detail("Choose a model the host offers or omit model to follow the profile.")
}
