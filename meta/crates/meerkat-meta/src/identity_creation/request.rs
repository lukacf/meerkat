//! Identity requests: what a requester asks, and the normalized request the
//! policy makes of it. The normalized request is what a decision holds,
//! what `render_v1` renders and what the executor runs.
//!
//! A refusal names the request field it concerns as a path into the request
//! as every surface writes it (`agents[1].labels`, `name`, `set.profile`,
//! `peers_add[0]`; see `family`), never into a type of this module.
//!
//! A request creates identities, or changes, archives, unarchives, removes
//! or adopts one. A create takes the declared spec a host's roster declares
//! an identity with (`DurableAgentSpec`) and its peers; an update changes
//! fields of that spec. Normalization checks everything the policy decides
//! on its own: the profile against the mob's profiles, reserved keys,
//! authority fields, peers against the peer rules, the batch, and the
//! approval outcome. The requester is recorded; an approval rule reads only
//! what the transport attributed to it (its kind, host surface, agent
//! identity, profile and authority labels), and who created an identity is
//! never read. What needs the identity's owner (names taken, open
//! decisions, the identity's spec digest, profile and authority labels) the
//! executor reads, and hands in here where normalization needs it
//! (`IdentityEntryFacts`, `PeerFacts`).

use std::collections::{BTreeMap, BTreeSet};

use meerkat_contracts::WireRuntimeBinding;
use meerkat_mob::{MobRuntimeMode, ProfileName};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::identity_first::{AgentAddressability, AgentIdentity, DisplayName, DurableAgentSpec};

use super::approval::{
    ApprovalPlan, PlanRequest, PlanTarget, PlannedOutcome, ToolsApprovalPlan, ToolsTargets,
    plan_approval, plan_approval_with_tools, plan_tools_approval,
};
use super::config::{ApprovalKind, ChangeClass, PeerOutcome, RequesterKind};
use super::digest::{Sha256Digest, canonical_digest, canonical_json};
use super::policy::{
    CORE_BATCH_MAX, DEFAULT_PEER_RULE_ID, IdentityCreationPolicy, PeerPolicy, PeerRule, is_key,
    is_meta_label,
};
use super::refusal::{IdentityRefusal, IdentityRefusalKind, NameTakenBy, RequestProblem};
use super::tool_overrides::{
    AgentToolOverrides, TOOL_OVERRIDES_NOT_STORED, ToolOverridesRequest, ToolsAgent,
    ToolsBySurface, ToolsView, row_holds_tool_overrides, tools_change_right, tools_change_standing,
};

/// The host surface of the console. A console requester is the host on
/// this surface.
pub const CONSOLE_SURFACE: &str = "console";

/// The most bytes the JSON text of a normalized request may take: the
/// durable decision owner's limit on the request body it holds. A request
/// past it is refused `text_too_large` at `request` before anything is held.
pub const REQUEST_BODY_MAX_BYTES: usize = 256 * 1024;

const FORMAT_REQUEST: &str = "meerkat.identity.request.v1";
const REFERENCE_MAX_BYTES: u64 = 1024;

/// The `unsupported` feature of a runtime binding that carries a bootstrap
/// token. The token is a credential, and a request, which a decision holds
/// and renders whole, never carries one.
const BOOTSTRAP_TOKEN_FEATURE: &str = "a bootstrap token in an identity request";

/// Who asks, as the transport attributed it: an agent from its session, the
/// host on one of its surfaces, or a human. Never taken from request
/// arguments.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Requester {
    /// A member identity.
    Agent {
        /// The member's identity.
        identity: String,
    },
    /// The host, on one of its surfaces (`console` for the console).
    Host {
        /// The surface.
        surface: String,
    },
    /// An authenticated human (reserved for console sign-in).
    Human {
        /// The human's principal key.
        principal: String,
    },
}

impl Requester {
    /// The requester's kind.
    pub fn kind(&self) -> RequesterKind {
        match self {
            Self::Agent { .. } => RequesterKind::Agent,
            Self::Host { .. } => RequesterKind::Host,
            Self::Human { .. } => RequesterKind::Human,
        }
    }

    /// The agent's identity, for an agent requester.
    pub fn agent_identity(&self) -> Option<&str> {
        match self {
            Self::Agent { identity } => Some(identity.as_str()),
            Self::Host { .. } | Self::Human { .. } => None,
        }
    }

    /// The host's surface, for a host requester.
    pub fn surface(&self) -> Option<&str> {
        match self {
            Self::Host { surface } => Some(surface.as_str()),
            Self::Agent { .. } | Self::Human { .. } => None,
        }
    }
}

/// What normalization knows of the requester, as the transport resolved
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequesterFacts {
    /// Who asks.
    pub requester: Requester,
    /// An agent's profile, for the requester selectors.
    pub profile: Option<String>,
    /// An agent's authority labels, for the requester selectors and the
    /// label approvers.
    pub authority_labels: BTreeMap<String, String>,
    /// What the requester's surface says of a change of tools by it: the
    /// Console refuses a signed-in person who is no administrator every
    /// one where its access rules are not enforced, and judges by the
    /// person's right on the agent where they are.
    pub(crate) tools_by_surface: ToolsBySurface,
    /// The requester's view of the mob's agents, where its call has one:
    /// a change of tools asks it whose tools the requester's surface lets
    /// it change (`tools_change_right`). `None` for a call with no view,
    /// which is asked nothing of it.
    pub(crate) tools_view: Option<ToolsView>,
}

impl RequesterFacts {
    /// An agent of this profile, with these authority labels.
    pub fn agent(
        identity: impl Into<String>,
        profile: impl Into<String>,
        authority_labels: BTreeMap<String, String>,
    ) -> Self {
        Self {
            requester: Requester::Agent {
                identity: identity.into(),
            },
            profile: Some(profile.into()),
            authority_labels,
            tools_by_surface: ToolsBySurface::Left,
            tools_view: None,
        }
    }

    /// The host on `surface`.
    pub fn host(surface: impl Into<String>) -> Self {
        Self {
            requester: Requester::Host {
                surface: surface.into(),
            },
            profile: None,
            authority_labels: BTreeMap::new(),
            tools_by_surface: ToolsBySurface::Left,
            tools_view: None,
        }
    }

    /// The console: the host on its console surface.
    pub fn console() -> Self {
        Self::host(CONSOLE_SURFACE)
    }

    /// The authenticated human `principal`: no profile and no authority
    /// labels.
    pub fn human(principal: impl Into<String>) -> Self {
        Self {
            requester: Requester::Human {
                principal: principal.into(),
            },
            profile: None,
            authority_labels: BTreeMap::new(),
            tools_by_surface: ToolsBySurface::Left,
            tools_view: None,
        }
    }
}

/// What normalization knows of an existing identity a request names as a
/// peer. An identity the caller has no facts for is unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PeerFacts {
    /// Its profile.
    pub profile: Option<String>,
    /// Its authority labels.
    pub authority_labels: BTreeMap<String, String>,
}

impl PeerFacts {
    /// An identity of this profile and authority labels.
    pub fn new(profile: Option<String>, authority_labels: BTreeMap<String, String>) -> Self {
        Self {
            profile,
            authority_labels,
        }
    }
}

/// What normalization reads besides the request: the requester, the mob's
/// profiles and the existing identities the request names as peers.
#[derive(Debug, Clone, Copy)]
pub struct RequestContext<'a> {
    /// The requester.
    pub requester: &'a RequesterFacts,
    /// The profiles of the mob definition: a request may name any of them.
    pub profiles: &'a BTreeSet<String>,
    /// The existing identities the request names as peers, by identity.
    pub peers: &'a BTreeMap<String, PeerFacts>,
}

/// The identity an update or a remove names, as its owner reads it: Core's
/// store for an identity created at run time, the host's roster for a
/// declared one. Its origin is not among the facts, since nothing here
/// depends on it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityEntryFacts {
    /// Its identity.
    pub identity: String,
    /// The digest of its spec: Core's digest of the spec in its row form
    /// (`CreatedIdentitySpec::spec_digest`), the one spec digest every
    /// surface shows. A change names the digest it read.
    pub spec_digest: Sha256Digest,
    /// Its spec revision, for an identity Core's store holds; a roster
    /// declares none.
    pub revision: Option<u64>,
    /// Its profile.
    pub profile: String,
    /// Its authority labels.
    pub authority_labels: BTreeMap<String, String>,
    /// Every label its record carries, as an update reads them: a reserved
    /// label the update leaves as it is stays, and one it would change or
    /// drop is refused. Empty when the caller gives none
    /// ([`Self::with_labels`]); every reserved label of an update is then
    /// refused.
    pub labels: BTreeMap<String, String>,
    /// The tool overrides its record holds: empty for an identity that
    /// follows its profile in every family, and when the caller gives none
    /// ([`Self::with_tool_overrides`]). An update that names the overrides
    /// the identity holds already changes nothing of them.
    pub tool_overrides: AgentToolOverrides,
}

impl IdentityEntryFacts {
    /// The identity `identity` of `profile`, at the spec whose digest is
    /// `spec_digest`, with its spec revision when its record counts one and
    /// its authority labels.
    pub fn new(
        identity: impl Into<String>,
        spec_digest: Sha256Digest,
        revision: Option<u64>,
        profile: impl Into<String>,
        authority_labels: BTreeMap<String, String>,
    ) -> Self {
        Self {
            identity: identity.into(),
            spec_digest,
            revision,
            profile: profile.into(),
            authority_labels,
            labels: BTreeMap::new(),
            tool_overrides: AgentToolOverrides::default(),
        }
    }

    /// This identity, whose record carries `labels`.
    #[must_use]
    pub fn with_labels(mut self, labels: BTreeMap<String, String>) -> Self {
        self.labels = labels;
        self
    }

    /// This identity, whose record holds the tool overrides
    /// `tool_overrides`.
    #[must_use]
    pub fn with_tool_overrides(mut self, tool_overrides: AgentToolOverrides) -> Self {
        self.tool_overrides = tool_overrides;
        self
    }
}

/// Host-attested facts about where a request came from: provenance only,
/// never authority. An agent request never carries it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SourceEvidence {
    /// The host adapter that attests it.
    pub attestor: String,
    /// What or whom the source is about.
    pub subject: String,
    /// The source event's reference.
    pub source_ref: String,
    /// When the source was observed, in UNIX milliseconds, as the attestor
    /// recorded it.
    pub observed_at_ms: u64,
}

impl SourceEvidence {
    /// Evidence from `attestor` about `subject`, of the event `source_ref`
    /// observed at `observed_at_ms`.
    pub fn new(
        attestor: impl Into<String>,
        subject: impl Into<String>,
        source_ref: impl Into<String>,
        observed_at_ms: u64,
    ) -> Self {
        Self {
            attestor: attestor.into(),
            subject: subject.into(),
            source_ref: source_ref.into(),
            observed_at_ms,
        }
    }
}

/// What the host plane adds to a request: a proposer (recorded, never
/// authority) and source evidence. An agent request carries neither.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequestEnvelope {
    /// Who proposed the request, as a reference.
    pub proposer: Option<String>,
    /// Host-attested source evidence.
    pub source_evidence: Option<SourceEvidence>,
}

/// One identity a create request asks for: the declared spec a host's
/// roster declares an identity with, and its peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CreateIdentitySpec {
    /// The identity's declared spec: its name, its profile (which gives
    /// its model, tools and wiring) and the rest of a roster row. A member
    /// the declared spec does not have is refused, never dropped.
    #[serde(deserialize_with = "closed_spec")]
    pub spec: DurableAgentSpec,
    /// The peers, by identity.
    #[serde(default)]
    pub peers: Vec<String>,
    /// The identity's tool overrides, beside its declared spec: a roster
    /// row declares none, and Core's row holds them for an identity a
    /// request created. Absent for an identity that follows its profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_overrides: Option<ToolOverridesRequest>,
    /// Optional Console section. This value is never a label or a policy input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_group: Option<String>,
}

impl CreateIdentitySpec {
    /// A request for the identity `spec` declares, with no peer.
    pub fn new(spec: DurableAgentSpec) -> Self {
        Self {
            spec,
            peers: Vec::new(),
            tool_overrides: None,
            presentation_group: None,
        }
    }
}

/// The members of a declared spec, as `DurableAgentSpec` serializes them. A
/// new field stops `normalized_spec`, which destructures every field, from
/// compiling, and a create that sets it is refused until it is listed here.
const SPEC_MEMBERS: &[&str] = &[
    "identity",
    "profile",
    "addressability",
    "display_name",
    "labels",
    "context",
    "additional_instructions",
    "initial_message",
    "runtime_mode_override",
    "backend",
    "binding",
    "placement",
];

/// A create's declared spec, closed on the request side: `DurableAgentSpec`
/// drops a member it does not have, and a request refuses it instead (a
/// tool list, a template or a misspelled field would otherwise do nothing).
fn closed_spec<'de, D>(deserializer: D) -> Result<DurableAgentSpec, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;
    let value = Value::deserialize(deserializer)?;
    if let Some(unknown) = value.as_object().and_then(|members| {
        members
            .keys()
            .find(|key| !SPEC_MEMBERS.contains(&key.as_str()))
    }) {
        return Err(D::Error::unknown_field(unknown, SPEC_MEMBERS));
    }
    DurableAgentSpec::deserialize(value).map_err(D::Error::custom)
}

/// What an update changes: fields of the identity's declared spec, and its
/// peers. Absent fields are unchanged. The name, the initial message and
/// how the identity's runtime is bound and placed (backend, binding,
/// placement) are its creation's, and an update does not change them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct UpdateSetSpec {
    /// The profile: a role migration from the identity's current one.
    #[serde(default)]
    pub profile: Option<ProfileName>,
    /// Select or clear a per-agent model without changing profiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<super::AgentModelChange>,
    /// Whether the identity accepts sends, or only dispatches.
    #[serde(default)]
    pub addressability: Option<AgentAddressability>,
    /// The runtime mode.
    #[serde(default)]
    pub runtime_mode_override: Option<MobRuntimeMode>,
    /// The display name.
    #[serde(default)]
    pub display_name: Option<DisplayName>,
    /// The additional instructions, replaced whole.
    #[serde(default)]
    pub additional_instructions: Option<Vec<String>>,
    /// The context, replaced whole. A null context is no change.
    #[serde(default)]
    pub context: Option<Value>,
    /// The labels that are no authority field, replaced whole.
    #[serde(default)]
    pub descriptive_labels: Option<BTreeMap<String, String>>,
    /// The authority fields, replaced whole.
    #[serde(default)]
    pub authority_fields: Option<BTreeMap<String, String>>,
    /// Peers to add.
    #[serde(default)]
    pub peers_add: Vec<String>,
    /// Peers to remove.
    #[serde(default)]
    pub peers_remove: Vec<String>,
    /// The tool overrides, replaced whole: the identity then overrides
    /// exactly the families named, and an empty value returns it to its
    /// profile in every family. Absent, they are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_overrides: Option<ToolOverridesRequest>,
    /// Optional Console section. This value is never a label or a policy input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_group: Option<String>,
    /// Remove the presentation choice without changing any agent labels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_presentation_group: bool,
    /// Whether the request this update was made from changes labels by
    /// removing keys alone (its `set.labels_remove`, with no
    /// `set.labels`): a refusal of the update for what a change of labels
    /// carries then names that member. The surface's request type sets
    /// it; it is no part of the update's written form.
    #[serde(skip)]
    pub(crate) labels_removed_only: bool,
}

/// An update of one identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct UpdateIdentitySpec {
    /// The identity.
    pub identity: String,
    /// The digest of the spec the requester read: the identity's
    /// `spec_digest` then.
    pub expected_spec_digest: Sha256Digest,
    /// What changes.
    #[serde(default)]
    pub set: UpdateSetSpec,
}

impl UpdateIdentitySpec {
    /// An update of `identity`, at the spec whose digest the requester
    /// read, that changes nothing yet.
    pub fn new(identity: impl Into<String>, expected_spec_digest: Sha256Digest) -> Self {
        Self {
            identity: identity.into(),
            expected_spec_digest,
            set: UpdateSetSpec::default(),
        }
    }
}

/// A removal of one identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct RemoveIdentitySpec {
    /// The identity.
    pub identity: String,
    /// The digest of the spec the requester read.
    pub expected_spec_digest: Sha256Digest,
}

impl RemoveIdentitySpec {
    /// A removal of `identity`, at the spec whose digest the requester
    /// read.
    pub fn new(identity: impl Into<String>, expected_spec_digest: Sha256Digest) -> Self {
        Self {
            identity: identity.into(),
            expected_spec_digest,
        }
    }
}

/// An archive of one identity: it keeps its name, its record, its
/// conversation and its memory, has no member, and deliveries to it are
/// refused until its unarchive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ArchiveIdentitySpec {
    /// The identity.
    pub identity: String,
    /// The digest of the spec the requester read.
    pub expected_spec_digest: Sha256Digest,
}

impl ArchiveIdentitySpec {
    /// An archive of `identity`, at the spec whose digest the requester
    /// read.
    pub fn new(identity: impl Into<String>, expected_spec_digest: Sha256Digest) -> Self {
        Self {
            identity: identity.into(),
            expected_spec_digest,
        }
    }
}

/// An unarchive of one archived identity: it comes back on its archived
/// session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct UnarchiveIdentitySpec {
    /// The identity.
    pub identity: String,
    /// The digest of the spec the requester read.
    pub expected_spec_digest: Sha256Digest,
}

impl UnarchiveIdentitySpec {
    /// An unarchive of `identity`, at the spec whose digest the requester
    /// read.
    pub fn new(identity: impl Into<String>, expected_spec_digest: Sha256Digest) -> Self {
        Self {
            identity: identity.into(),
            expected_spec_digest,
        }
    }
}

/// An adoption of one identity: it is released from configuration. From
/// the adoption on it is changed at run time and configuration no longer
/// declares it. It keeps its name, its member, its session and its history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AdoptIdentitySpec {
    /// The identity.
    pub identity: String,
    /// The digest of the spec the requester read: the identity's
    /// `spec_digest` then, which is the spec the adoption records.
    pub expected_spec_digest: Sha256Digest,
}

impl AdoptIdentitySpec {
    /// An adoption of `identity`, at the spec whose digest the requester
    /// read.
    pub fn new(identity: impl Into<String>, expected_spec_digest: Sha256Digest) -> Self {
        Self {
            identity: identity.into(),
            expected_spec_digest,
        }
    }
}

/// Why an edge to a peer exists: the peer rule that allowed it. Who asked,
/// or who created either end, is never a basis.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "basis", rename_all = "snake_case")]
#[non_exhaustive]
pub enum EdgeBasis {
    /// A peer rule (or the peer rules' default, `default`) allowed it.
    Rule {
        /// The rule's id.
        id: String,
    },
}

impl EdgeBasis {
    /// The basis the deciding rule records: its id, or the default's.
    fn of_rule(rule: Option<&PeerRule>) -> Self {
        Self::Rule {
            id: rule.map_or(DEFAULT_PEER_RULE_ID, PeerRule::id).to_owned(),
        }
    }
}

/// What the peer rules give one peer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PeerVerdict {
    /// The edge is allowed, on this basis.
    Allowed {
        /// The edge's basis.
        basis: EdgeBasis,
    },
    /// The edge needs a human decision.
    NeedsApproval {
        /// The edge's basis.
        basis: EdgeBasis,
        /// The deciding rule; `None` for the default.
        rule: Option<String>,
        /// The rule's reason.
        reason: Option<String>,
    },
    /// The edge is refused.
    Denied {
        /// The deciding rule; `None` for the default.
        rule: Option<String>,
        /// The rule's reason.
        reason: Option<String>,
    },
}

/// What the peer rules give `peer`, of these facts: the strictest outcome
/// of every rule whose target selects it (the first such rule in
/// declaration order decides the basis), or the default when none does.
///
/// Under a policy as a mob beside the launch mob applies it, a rule whose
/// target names peers only tightens: the rules that name none decide
/// first, with the default when none of them selects the peer, and a rule
/// that names the peer decides only when it is stricter than that.
pub fn evaluate_peer(rules: &PeerPolicy, peer: &str, facts: &PeerFacts) -> PeerVerdict {
    let names_only_tighten = rules.names_only_tighten();
    let selects = |rule: &PeerRule| {
        rule.target().matches(
            Some(peer),
            facts.profile.as_deref(),
            &facts.authority_labels,
        )
    };
    let mut decisive: Option<&PeerRule> = None;
    for rule in rules.rules() {
        if names_only_tighten && rule.target().names_identities() {
            continue;
        }
        if selects(rule) && decisive.is_none_or(|current| rule.outcome() > current.outcome()) {
            decisive = Some(rule);
        }
    }
    if names_only_tighten {
        let mut strictest = decisive.map_or(rules.default_outcome(), PeerRule::outcome);
        for rule in rules
            .rules()
            .iter()
            .filter(|rule| rule.target().names_identities())
        {
            if selects(rule) && rule.outcome() > strictest {
                strictest = rule.outcome();
                decisive = Some(rule);
            }
        }
    }
    let outcome = decisive.map_or(rules.default_outcome(), PeerRule::outcome);
    let rule = decisive.map(|rule| rule.id().to_owned());
    let reason = decisive.and_then(PeerRule::reason).map(str::to_owned);
    match outcome {
        PeerOutcome::Allow => PeerVerdict::Allowed {
            basis: EdgeBasis::of_rule(decisive),
        },
        PeerOutcome::RequireApproval => PeerVerdict::NeedsApproval {
            basis: EdgeBasis::of_rule(decisive),
            rule,
            reason,
        },
        PeerOutcome::Deny => PeerVerdict::Denied { rule, reason },
    }
}

/// A consequence the policy states about a request: rendered as one line,
/// and approved with it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Consequence {
    /// The identity it concerns.
    pub identity: String,
    /// What it is.
    pub effect: ConsequenceEffect,
}

/// What a consequence is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConsequenceEffect {
    /// A peer the peer rules give only under a human decision.
    PeerNeedsApproval {
        /// The peer.
        peer: String,
        /// The deciding rule; `None` for the default.
        rule: Option<String>,
        /// The rule's reason.
        reason: Option<String>,
    },
    /// An authority field the decision makes authority.
    AuthorityField {
        /// The reserved label key.
        key: String,
        /// The value.
        value: String,
    },
    /// A create binds this identity to a specific model instead of following
    /// the profile's model. This is part of the approved request, not a label.
    /// A 0.9.23 reader refuses this unknown effect in a saved decision rather
    /// than executing it as inheritance. Ordinary creates add no effect.
    ModelSelection {
        /// The exact model selected from the host's list for the profile.
        model: super::AgentModelChoice,
        /// Original position, for a refusal after approval. Diagnostic only:
        /// an agent's name, not the order of the batch, binds the model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submitted_at: Option<u8>,
    },
}

impl Consequence {
    fn new(identity: &str, effect: ConsequenceEffect) -> Self {
        Self {
            identity: identity.to_owned(),
            effect,
        }
    }
}

/// One identity of a normalized create request: its declared spec, as a
/// roster would declare it, and its peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CreatedSpec {
    /// The declared spec, its context in canonical form.
    pub spec: DurableAgentSpec,
    /// The peers, with each edge's basis.
    pub peers: BTreeMap<String, EdgeBasis>,
    /// The tool overrides. Not written for an identity that follows its
    /// profile, so such a request keeps the form and the digest it had
    /// before a request could carry them.
    #[serde(default, skip_serializing_if = "AgentToolOverrides::is_inherit")]
    pub tool_overrides: AgentToolOverrides,
    /// Optional Console section. This value is never a label or a policy input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_group: Option<String>,
}

/// A profile change: the role migration of an identity from its profile
/// to another of the mob's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ProfileChange {
    /// The profile it migrates from: its current one.
    pub from: ProfileName,
    /// The profile it migrates to.
    pub to: ProfileName,
}

/// A normalized update of one identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UpdatedSpec {
    /// The identity.
    pub identity: String,
    /// The digest of the spec it updates.
    pub expected_spec_digest: Sha256Digest,
    /// The profile change: a role migration.
    pub profile: Option<ProfileChange>,
    /// The per-agent choice, bound into both the request and the decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<super::AgentModelChange>,
    /// The new addressability.
    pub addressability: Option<AgentAddressability>,
    /// The new runtime mode.
    pub runtime_mode_override: Option<MobRuntimeMode>,
    /// The new display name.
    pub display_name: Option<DisplayName>,
    /// The new additional instructions.
    pub additional_instructions: Option<Vec<String>>,
    /// The new context, in canonical form.
    pub context: Option<Value>,
    /// The new labels that are no authority field.
    pub descriptive_labels: Option<BTreeMap<String, String>>,
    /// The new authority fields.
    pub authority_fields: Option<BTreeMap<String, String>>,
    /// Peers added, with each edge's basis.
    pub peers_add: BTreeMap<String, EdgeBasis>,
    /// Peers removed.
    pub peers_remove: BTreeSet<String>,
    /// The new tool overrides, replacing what the identity holds: the
    /// empty value returns it to its profile in every family. Absent when
    /// the update leaves them as they are, and then not written, so such
    /// an update keeps the form and the digest it had before an update
    /// could carry them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_overrides: Option<AgentToolOverrides>,
    /// Optional Console section. This value is never a label or a policy input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_group: Option<String>,
    /// Remove the presentation choice without changing any agent labels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_presentation_group: bool,
}

impl UpdatedSpec {
    /// Whether the update carries tool overrides: it changes something a
    /// rule for a change of tools can select the identity by (its profile,
    /// its authority labels), names no new overrides, and the identity's
    /// record holds some (`stored`). Such an update is also a change of
    /// tools for the identity as it leaves it, where those rules may give
    /// another outcome. The stored set itself is kept by an update that is
    /// admitted.
    pub(crate) fn carries_tools(&self, stored: &AgentToolOverrides) -> bool {
        (self.profile.is_some() || self.authority_fields.is_some())
            && self.tool_overrides.is_none()
            && !stored.is_inherit()
    }

    /// The labels of an identity whose record carries `now`, as the update
    /// leaves them. The labels are two halves, the authority fields
    /// (`is_authority_field` says which keys those are) and the rest: each
    /// half is replaced whole where the update names it and stays as it is
    /// where it does not. The write of the identity's row and every
    /// judgment of the identity as the update leaves it read them here.
    pub(crate) fn labels_left(
        &self,
        now: &BTreeMap<String, String>,
        is_authority_field: impl Fn(&str) -> bool,
    ) -> BTreeMap<String, String> {
        let (authority_now, descriptive_now): (BTreeMap<String, String>, BTreeMap<String, String>) =
            now.iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .partition(|(key, _)| is_authority_field(key));
        let mut labels = self.descriptive_labels.clone().unwrap_or(descriptive_now);
        labels.extend(self.authority_fields.clone().unwrap_or(authority_now));
        labels
    }

    /// The request member through which the update carries tool overrides
    /// ([`Self::carries_tools`]): the move where it moves the identity,
    /// otherwise the member its change of labels was sent in
    /// (`labels_removed_only`: the request removes keys and sets none).
    pub(crate) fn carrying_field(&self, labels_removed_only: bool) -> &'static str {
        if self.profile.is_some() {
            "set.profile"
        } else if labels_removed_only {
            "set.labels_remove"
        } else {
            "set.labels"
        }
    }

    /// Whether the update changes the identity's tools, and for which of
    /// its two targets the rules for a change of tools are asked then: the
    /// identity as the update leaves it, for a set it carries
    /// ([`Self::carries_tools`]); the identity as it is, for an update
    /// that leaves it with no overrides at all (a reset), so that removing
    /// a label, or a move, together with a reset is one step; both, for an
    /// update that names any other set. `None` for an update that changes
    /// no tools. Every judgment of an update asks here: the one made when
    /// it is asked for and the one made when a held update is carried out.
    pub(crate) fn tools_targets(&self, stored: &AgentToolOverrides) -> Option<ToolsTargets> {
        if self.carries_tools(stored) {
            return Some(ToolsTargets::AsItLeaves);
        }
        self.tool_overrides.as_ref().map(|overrides| {
            if overrides.is_inherit() {
                ToolsTargets::AsItIs
            } else {
                ToolsTargets::Every
            }
        })
    }

    /// The change classes the update touches. A change of the identity's
    /// tools is none of them: an update that names tool overrides and
    /// nothing else touches no class (the crate's `tools_targets` says
    /// whether an update changes tools).
    pub fn change_classes(&self) -> BTreeSet<ChangeClass> {
        let Self {
            identity: _,
            expected_spec_digest: _,
            profile,
            model,
            addressability,
            runtime_mode_override,
            display_name,
            additional_instructions,
            context,
            descriptive_labels,
            authority_fields,
            peers_add,
            peers_remove,
            tool_overrides: _,
            presentation_group,
            clear_presentation_group,
        } = self;
        let mut classes = BTreeSet::new();
        if display_name.is_some()
            || presentation_group.is_some()
            || *clear_presentation_group
            || additional_instructions.is_some()
            || context.is_some()
            || descriptive_labels.is_some()
        {
            classes.insert(ChangeClass::Descriptive);
        }
        if model.is_some() || addressability.is_some() || runtime_mode_override.is_some() {
            classes.insert(ChangeClass::Capability);
        }
        if !peers_add.is_empty() || !peers_remove.is_empty() {
            classes.insert(ChangeClass::Peers);
        }
        if authority_fields.is_some() {
            classes.insert(ChangeClass::Authority);
        }
        if profile.is_some() {
            classes.insert(ChangeClass::Profile);
        }
        classes
    }
}

/// What a normalized request does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum RequestAction {
    /// Create these identities, in the byte order of their names, all or
    /// nothing.
    Create {
        /// The identities.
        identities: Vec<CreatedSpec>,
    },
    /// Update one identity.
    Update(Box<UpdatedSpec>),
    /// Remove one identity.
    Remove {
        /// The identity.
        identity: String,
        /// The digest of the spec the requester read.
        expected_spec_digest: Sha256Digest,
    },
    /// Archive one identity.
    Archive {
        /// The identity.
        identity: String,
        /// The digest of the spec the requester read.
        expected_spec_digest: Sha256Digest,
    },
    /// Unarchive one archived identity.
    Unarchive {
        /// The identity.
        identity: String,
        /// The digest of the spec the requester read.
        expected_spec_digest: Sha256Digest,
    },
    /// Adopt one identity: release it from configuration.
    Adopt {
        /// The identity.
        identity: String,
        /// The digest of the spec the requester read, which the adoption
        /// records.
        expected_spec_digest: Sha256Digest,
    },
}

impl RequestAction {
    /// The action's stable token: `create`, `update`, `remove`, `archive`,
    /// `unarchive` or `adopt`.
    pub fn token(&self) -> &'static str {
        match self {
            Self::Create { .. } => "create",
            Self::Update(_) => "update",
            Self::Remove { .. } => "remove",
            Self::Archive { .. } => "archive",
            Self::Unarchive { .. } => "unarchive",
            Self::Adopt { .. } => "adopt",
        }
    }

    /// The identities the action names, in the order it names them.
    pub fn identities(&self) -> Vec<&str> {
        match self {
            Self::Create { identities } => identities
                .iter()
                .map(|created| created.spec.identity.as_str())
                .collect(),
            Self::Update(update) => vec![update.identity.as_str()],
            Self::Remove { identity, .. }
            | Self::Archive { identity, .. }
            | Self::Unarchive { identity, .. }
            | Self::Adopt { identity, .. } => vec![identity.as_str()],
        }
    }
}

/// A normalized identity request: what a decision holds, what `render_v1`
/// renders, and what the executor runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct IdentityRequest {
    /// Who asks.
    pub requester: Requester,
    /// Who proposed it (host plane): recorded, never authority.
    pub proposer: Option<String>,
    /// Host-attested source evidence: provenance, never authority.
    pub source_evidence: Option<SourceEvidence>,
    /// What it does.
    pub action: RequestAction,
    /// The consequences the policy states.
    pub consequences: BTreeSet<Consequence>,
}

impl IdentityRequest {
    /// The decision kind a decision on it holds: `identity.create`,
    /// `identity.update`, `identity.remove`, `identity.archive`,
    /// `identity.unarchive` or `identity.adopt`.
    pub fn decision_kind(&self) -> &'static str {
        match self.action {
            RequestAction::Create { .. } => "identity.create",
            RequestAction::Update(_) => "identity.update",
            RequestAction::Remove { .. } => "identity.remove",
            RequestAction::Archive { .. } => "identity.archive",
            RequestAction::Unarchive { .. } => "identity.unarchive",
            RequestAction::Adopt { .. } => "identity.adopt",
        }
    }

    /// The request as JSON: the body a decision holds.
    pub fn to_json(&self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(self)
    }

    /// The request's digest: sha256 of its canonical JSON. Receipts and
    /// replays compare it; the subject digest is the rendering's.
    pub fn request_digest(&self) -> Result<Sha256Digest, serde_json::Error> {
        // A held request remembers where to report an error, but the
        // request is the same when the caller permutes its batch. Retain
        // the identity and model in the digest, not the diagnostic index.
        let mut canonical;
        let request = if self.selected_models().next().is_some() {
            canonical = self.clone();
            canonical.consequences = canonical
                .consequences
                .into_iter()
                .map(|mut consequence| {
                    if let ConsequenceEffect::ModelSelection { submitted_at, .. } =
                        &mut consequence.effect
                    {
                        *submitted_at = None;
                    }
                    consequence
                })
                .collect();
            &canonical
        } else {
            self
        };
        Ok(canonical_digest(
            &json!({ "format": FORMAT_REQUEST, "request": request.to_json()? }),
        ))
    }
}

/// A normalized request and its approval plan.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NormalizedRequest {
    /// The request.
    pub request: IdentityRequest,
    /// Which outcome it gets.
    pub plan: ApprovalPlan,
    /// The member at which the requester's right on an agent's tools was
    /// asked for this request (`tools_change_right`): the member that
    /// names tool overrides, or the one that carries the set an agent's
    /// record holds. `None` for a request that asked none. The gate reads
    /// it where such a request would be held for a decision.
    pub(crate) tools_right_at: Option<String>,
    /// What the rules for a change of tools gave by themselves, where the
    /// request changes an agent's tools beside the change classes it
    /// touches: the strictest of their outcomes. [`Self::plan`] holds the
    /// stricter of that and of what the classes' rules give, and names the
    /// class. `None` for a request that changes no tools.
    pub tools_outcome: Option<ApprovalKind>,
}

/// A normalized update that changes an agent's tools and touches no change
/// class, with its plan: what the rules for a change of tools give it. No
/// change class decided, so it is no [`NormalizedRequest`], whose plan
/// names one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NormalizedToolsUpdate {
    /// The request.
    pub request: IdentityRequest,
    /// Which outcome it gets.
    pub plan: ToolsApprovalPlan,
    /// The member at which the requester's right on the agent's tools was
    /// asked ([`NormalizedRequest::tools_right_at`]).
    pub(crate) tools_right_at: Option<String>,
}

/// A normalized update: one that touches change classes, or one that
/// changes an agent's tools alone ([`normalize_any_update`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NormalizedUpdate {
    /// It touches at least one change class; it may change tools too.
    Classes(NormalizedRequest),
    /// It changes the agent's tools and touches no change class.
    ToolsAlone(NormalizedToolsUpdate),
}

/// A normalized request as the family carries it from its judgment to its
/// hold or its commit: planned under its change classes, or under the
/// rules for a change of tools alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NormalizedChange {
    /// A request that touches at least one change class.
    Classes(NormalizedRequest),
    /// An update that changes an agent's tools and touches no class.
    ToolsAlone(NormalizedToolsUpdate),
}

impl NormalizedChange {
    /// The request.
    pub(crate) fn request(&self) -> &IdentityRequest {
        match self {
            Self::Classes(normalized) => &normalized.request,
            Self::ToolsAlone(normalized) => &normalized.request,
        }
    }

    /// The outcome the rules give it.
    pub(crate) fn outcome(&self) -> &PlannedOutcome {
        match self {
            Self::Classes(normalized) => &normalized.plan.outcome,
            Self::ToolsAlone(normalized) => &normalized.plan.outcome,
        }
    }

    /// The timeout of a decision on it, in milliseconds.
    pub(crate) fn timeout_ms(&self) -> u64 {
        match self {
            Self::Classes(normalized) => normalized.plan.timeout_ms,
            Self::ToolsAlone(normalized) => normalized.plan.timeout_ms,
        }
    }

    /// The member at which the requester's right on an agent's tools was
    /// asked for it, if it asked one.
    pub(crate) fn tools_right_at(&self) -> Option<&str> {
        match self {
            Self::Classes(normalized) => normalized.tools_right_at.as_deref(),
            Self::ToolsAlone(normalized) => normalized.tools_right_at.as_deref(),
        }
    }
}

impl From<NormalizedRequest> for NormalizedChange {
    fn from(normalized: NormalizedRequest) -> Self {
        Self::Classes(normalized)
    }
}

impl From<NormalizedUpdate> for NormalizedChange {
    fn from(normalized: NormalizedUpdate) -> Self {
        match normalized {
            NormalizedUpdate::Classes(normalized) => Self::Classes(normalized),
            NormalizedUpdate::ToolsAlone(normalized) => Self::ToolsAlone(normalized),
        }
    }
}

fn refused(kind: IdentityRefusalKind, field: impl Into<String>) -> IdentityRefusal {
    IdentityRefusal::new(kind).at(field)
}

/// The name Core's mob holds the identity `name` under: its member id, in
/// Meta's one encoding of an identity into a member id. `None` for a name
/// that is no identity name; for a name in the reserved member-id
/// namespace (one that starts with the `mk--` marker), which every public
/// door refuses, so an identity of that name could never be addressed; for
/// a name in the namespace of generated runtime aliases (every name that
/// starts with `rt:`, with or without a generation), whose public alias
/// would be another identity's; and for a name the encoding maps to
/// another identity, whose doors would act on another member than the one
/// the change names. Normalization refuses such a name `invalid_name`,
/// whoever asks, for a create and for an adoption, and the executor names
/// every identity to Core through here.
pub fn core_member_name(name: &str) -> Option<meerkat_mob::AgentIdentity> {
    AgentIdentity::parse(name).ok()?;
    if crate::member_comms_id::uses_reserved_roster_marker(name)
        || crate::member_comms_id::is_reserved_generated_alias(name)
    {
        return None;
    }
    let member = crate::member_comms_id::mob_member_id(name);
    (crate::member_comms_id::durable_identity_for_roster_member(member.as_str()) == name)
        .then_some(member)
}

/// The identity name Core's member id `member` stands for: the inverse of
/// [`core_member_name`] for every name it admits.
pub fn identity_name_of_member(member: &meerkat_mob::AgentIdentity) -> String {
    crate::member_comms_id::durable_identity_for_roster_member(member.as_str())
}

/// Refuse a name [`core_member_name`] does not admit.
fn check_name(name: &str, field: &str) -> Result<(), IdentityRefusal> {
    match core_member_name(name) {
        Some(_) => Ok(()),
        None => Err(refused(IdentityRefusalKind::InvalidName, field)),
    }
}

/// `normalized`, unless its request's JSON text is past
/// `REQUEST_BODY_MAX_BYTES`. A request that cannot be serialized could not
/// be held either, and is refused the same way.
fn within_body_limit(normalized: NormalizedRequest) -> Result<NormalizedRequest, IdentityRefusal> {
    request_within_body_limit(&normalized.request)?;
    Ok(normalized)
}

/// Refuse `request` where its JSON text is past `REQUEST_BODY_MAX_BYTES`.
pub(super) fn request_within_body_limit(request: &IdentityRequest) -> Result<(), IdentityRefusal> {
    let size = serde_json::to_vec(request).map_or(usize::MAX, |body| body.len());
    if size > REQUEST_BODY_MAX_BYTES {
        return Err(refused(
            IdentityRefusalKind::TextTooLarge {
                limit: REQUEST_BODY_MAX_BYTES as u64,
            },
            "request",
        ));
    }
    Ok(())
}

fn check_envelope(
    requester: &Requester,
    envelope: &RequestEnvelope,
) -> Result<(), IdentityRefusal> {
    if requester.kind() == RequesterKind::Agent {
        if envelope.proposer.is_some() {
            return Err(refused(
                IdentityRefusalKind::InvalidRequest {
                    problem: RequestProblem::Conflicting,
                },
                "proposer",
            ));
        }
        if envelope.source_evidence.is_some() {
            return Err(refused(
                IdentityRefusalKind::InvalidRequest {
                    problem: RequestProblem::Conflicting,
                },
                "source_evidence",
            ));
        }
    }
    if let Some(proposer) = &envelope.proposer {
        check_size(proposer, REFERENCE_MAX_BYTES, "proposer")?;
    }
    if let Some(evidence) = &envelope.source_evidence {
        check_size(
            &evidence.attestor,
            REFERENCE_MAX_BYTES,
            "source_evidence.attestor",
        )?;
        check_size(
            &evidence.subject,
            REFERENCE_MAX_BYTES,
            "source_evidence.subject",
        )?;
        check_size(
            &evidence.source_ref,
            REFERENCE_MAX_BYTES,
            "source_evidence.source_ref",
        )?;
    }
    Ok(())
}

fn check_size(text: &str, limit: u64, field: &str) -> Result<(), IdentityRefusal> {
    if text.len() as u64 > limit {
        return Err(refused(IdentityRefusalKind::TextTooLarge { limit }, field));
    }
    Ok(())
}

/// Whether the mob defines `profile`, which a request may then name; a
/// profile it lacks is `profile_unknown`.
fn mob_profile(
    context: &RequestContext<'_>,
    profile: &ProfileName,
    field: &str,
) -> Result<(), IdentityRefusal> {
    if context.profiles.contains(profile.as_str()) {
        return Ok(());
    }
    Err(refused(
        IdentityRefusalKind::ProfileUnknown {
            profile: profile.as_str().to_owned(),
        },
        field,
    ))
}

/// A context in canonical form: object keys in byte order at every depth,
/// numbers as canonical JSON writes them. Context is no authority input,
/// so any key may name it.
fn normalized_context(context: &Value, field: &str) -> Result<Value, IdentityRefusal> {
    serde_json::from_str(&canonical_json(context)).map_err(|_| {
        refused(
            IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Malformed,
            },
            field,
        )
    })
}

/// A context a request gives, in canonical form; a null context is none,
/// as its JSON reads.
fn given_context(context: Option<&Value>, field: &str) -> Result<Option<Value>, IdentityRefusal> {
    context
        .filter(|value| !value.is_null())
        .map(|value| normalized_context(value, field))
        .transpose()
}

/// A label that is no authority field: a key in the label key alphabet
/// that is not reserved, and a value without control characters. A value
/// has no length limit of its own; the request body's bound is the only
/// one.
fn descriptive_label(
    policy: &IdentityCreationPolicy,
    key: &str,
    value: &str,
    field: &str,
) -> Result<(), IdentityRefusal> {
    let malformed = IdentityRefusalKind::InvalidRequest {
        problem: RequestProblem::Malformed,
    };
    if !is_key(key) {
        return Err(refused(malformed, field));
    }
    if policy.is_reserved_label(key) {
        return Err(refused(
            IdentityRefusalKind::ReservedKey {
                key: key.to_owned(),
            },
            field,
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(refused(malformed, format!("{field}.{key}")));
    }
    Ok(())
}

/// The authority fields among a declared spec's labels: each label on a
/// key the policy declares an authority field, with a value it allows. A
/// Meta key is refused before any authority field is looked up, and any
/// other label is descriptive (`descriptive_label`).
fn declared_authority(
    policy: &IdentityCreationPolicy,
    labels: &BTreeMap<String, String>,
    field: &str,
) -> Result<BTreeMap<String, String>, IdentityRefusal> {
    let mut authority = BTreeMap::new();
    for (key, value) in labels {
        if is_meta_label(key) {
            return Err(refused(
                IdentityRefusalKind::ReservedKey { key: key.clone() },
                field,
            ));
        }
        match policy.authority_field(key) {
            Some(rule) if rule.allows(value) => {
                authority.insert(key.clone(), value.clone());
            }
            Some(_) => {
                return Err(refused(
                    IdentityRefusalKind::AuthorityFieldInvalid { key: key.clone() },
                    field,
                ));
            }
            None => descriptive_label(policy, key, value, field)?,
        }
    }
    Ok(authority)
}

/// A create's declared spec, checked: no bootstrap token, and its context
/// in canonical form. Every other field is the spec's as declared.
fn normalized_spec(
    spec: &DurableAgentSpec,
    path: &str,
) -> Result<DurableAgentSpec, IdentityRefusal> {
    let DurableAgentSpec {
        identity,
        profile,
        addressability,
        display_name,
        labels,
        context,
        additional_instructions,
        initial_message,
        runtime_mode_override,
        backend,
        binding,
        placement,
    } = spec;
    if let Some(WireRuntimeBinding::External {
        bootstrap_token: Some(_),
        ..
    }) = binding
    {
        return Err(refused(
            IdentityRefusalKind::Unsupported {
                feature: BOOTSTRAP_TOKEN_FEATURE.to_owned(),
            },
            path,
        ));
    }
    let context = given_context(context.as_ref(), &format!("{path}.context"))?;
    Ok(DurableAgentSpec {
        identity: identity.clone(),
        profile: profile.clone(),
        addressability: *addressability,
        display_name: display_name.clone(),
        labels: labels.clone(),
        context,
        additional_instructions: additional_instructions.clone(),
        initial_message: initial_message.clone(),
        runtime_mode_override: *runtime_mode_override,
        backend: *backend,
        binding: binding.clone(),
        placement: placement.clone(),
    })
}

/// The identities a request's peers resolve against: those the same
/// request creates, then those that exist.
struct PeerScope<'a> {
    batch: &'a BTreeMap<String, PeerFacts>,
    existing: &'a BTreeMap<String, PeerFacts>,
}

/// The peers of one identity with each edge's basis, checked against the
/// peer rules. A peer that needs approval is a consequence. Returns whether
/// any peer needs approval.
fn peer_edges(
    policy: &IdentityCreationPolicy,
    scope: &PeerScope<'_>,
    identity: &str,
    peers: &[String],
    field: &str,
    consequences: &mut BTreeSet<Consequence>,
) -> Result<(BTreeMap<String, EdgeBasis>, bool), IdentityRefusal> {
    let mut edges = BTreeMap::new();
    let mut needs_approval = false;
    for (index, peer) in peers.iter().enumerate() {
        let peer_field = format!("{field}[{index}]");
        if peer == identity {
            return Err(refused(
                IdentityRefusalKind::PeerNotAllowed {
                    identity: peer.clone(),
                },
                peer_field,
            ));
        }
        let Some(facts) = scope.batch.get(peer).or_else(|| scope.existing.get(peer)) else {
            return Err(refused(IdentityRefusalKind::PeerUnknown, peer_field));
        };
        let basis = match evaluate_peer(policy.peers(), peer, facts) {
            PeerVerdict::Allowed { basis } => basis,
            PeerVerdict::NeedsApproval {
                basis,
                rule,
                reason,
            } => {
                needs_approval = true;
                consequences.insert(Consequence::new(
                    identity,
                    ConsequenceEffect::PeerNeedsApproval {
                        peer: peer.clone(),
                        rule,
                        reason,
                    },
                ));
                basis
            }
            PeerVerdict::Denied { .. } => {
                return Err(refused(
                    IdentityRefusalKind::PeerNotAllowed {
                        identity: peer.clone(),
                    },
                    peer_field,
                ));
            }
        };
        edges.insert(peer.clone(), basis);
    }
    Ok((edges, needs_approval))
}

/// The Console's presentation field is outside both sets of labels.
/// Normalize before hashing or showing a proposed change to an approver.
fn normalized_presentation_group(
    value: Option<&str>,
    field: &str,
) -> Result<Option<String>, IdentityRefusal> {
    let Some(value) = value else { return Ok(None) };
    let value = value.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(refused(
            IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Malformed,
            },
            field,
        ));
    }
    Ok(Some(value.to_owned()))
}

/// One identity of a create batch, checked before its peers are.
struct Checked<'a> {
    index: usize,
    request: &'a CreateIdentitySpec,
    authority: BTreeMap<String, String>,
}

/// Normalize a create request of `specs`, all or nothing.
pub fn normalize_create(
    policy: &IdentityCreationPolicy,
    context: &RequestContext<'_>,
    envelope: RequestEnvelope,
    specs: &[CreateIdentitySpec],
) -> Result<NormalizedRequest, IdentityRefusal> {
    let requester = context.requester;
    check_envelope(&requester.requester, &envelope)?;
    if specs.is_empty() {
        return Err(refused(
            IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Empty,
            },
            "agents",
        ));
    }
    if specs.len() as u64 > CORE_BATCH_MAX {
        return Err(refused(
            IdentityRefusalKind::BatchTooLarge {
                max: CORE_BATCH_MAX,
            },
            "agents",
        ));
    }
    let mut checked: BTreeMap<&str, Checked<'_>> = BTreeMap::new();
    let mut batch: BTreeMap<String, PeerFacts> = BTreeMap::new();
    for (index, request) in specs.iter().enumerate() {
        let path = format!("agents[{index}]");
        let spec = &request.spec;
        let identity = spec.identity.as_str();
        check_name(identity, &format!("{path}.name"))?;
        if checked.contains_key(identity) {
            return Err(refused(
                IdentityRefusalKind::NameTaken {
                    by: NameTakenBy::Identity,
                },
                format!("{path}.name"),
            ));
        }
        mob_profile(context, &spec.profile, &format!("{path}.profile"))?;
        let authority = declared_authority(policy, &spec.labels, &format!("{path}.labels"))?;
        batch.insert(
            identity.to_owned(),
            PeerFacts::new(Some(spec.profile.as_str().to_owned()), authority.clone()),
        );
        checked.insert(
            identity,
            Checked {
                index,
                request,
                authority,
            },
        );
    }
    let scope = PeerScope {
        batch: &batch,
        existing: context.peers,
    };
    let mut consequences = BTreeSet::new();
    let mut raise = false;
    let mut identities = Vec::with_capacity(checked.len());
    // The first identity that carries tool overrides, by its place in the
    // request.
    let mut overridden: Option<usize> = None;
    // The first identity whose request names tool overrides, by its place
    // in the request: where the requester's right on an agent's tools was
    // asked.
    let mut right_asked: Option<usize> = None;
    for (identity, entry) in &checked {
        let path = format!("agents[{}]", entry.index);
        let spec = normalized_spec(&entry.request.spec, &path)?;
        let tool_overrides = match &entry.request.tool_overrides {
            Some(overrides) => {
                let field = format!("{path}.tool_overrides");
                tools_change_standing(requester, &field)?;
                // The agent as this create would make it.
                tools_change_right(
                    requester,
                    &[ToolsAgent {
                        name: identity,
                        profile: spec.profile.as_str(),
                        labels: &spec.labels,
                    }],
                    &field,
                )?;
                right_asked = Some(right_asked.map_or(entry.index, |first| first.min(entry.index)));
                overrides.normalized(&requester.requester, &field)?
            }
            None => AgentToolOverrides::default(),
        };
        if !tool_overrides.is_inherit() {
            overridden = Some(overridden.map_or(entry.index, |first| first.min(entry.index)));
        }
        for (key, value) in &entry.authority {
            consequences.insert(Consequence::new(
                identity,
                ConsequenceEffect::AuthorityField {
                    key: key.clone(),
                    value: value.clone(),
                },
            ));
        }
        let (peers, peers_need_approval) = peer_edges(
            policy,
            &scope,
            identity,
            &entry.request.peers,
            &format!("{path}.peers"),
            &mut consequences,
        )?;
        raise |= peers_need_approval;
        identities.push(CreatedSpec {
            presentation_group: normalized_presentation_group(
                entry.request.presentation_group.as_deref(),
                &format!("{path}.presentation_group"),
            )?,
            spec,
            peers,
            tool_overrides,
        });
    }
    let targets: Vec<PlanTarget<'_>> = checked
        .iter()
        .map(|(identity, entry)| PlanTarget {
            identity,
            profile: entry.request.spec.profile.as_str(),
            authority_labels: &entry.authority,
        })
        .collect();
    let authority_field = checked
        .values()
        .find_map(|entry| entry.authority.keys().next().cloned());
    let classes = BTreeSet::from([ChangeClass::Create]);
    let asked = PlanRequest {
        classes: &classes,
        targets: &targets,
        raise,
        authority_field: authority_field.as_deref(),
    };
    // A create that gives an agent tool overrides is a create and a change
    // of that agent's tools: the rules for a change of tools are asked of
    // each identity it gives a set, as the create makes it, and the plan
    // is the stricter of what the two give.
    let given_tools = created_with_tools(&identities, &targets);
    let (plan, tools_outcome) = if given_tools.is_empty() {
        (plan_approval(policy.approval(), requester, &asked)?, None)
    } else {
        let (plan, tools) =
            plan_approval_with_tools(policy.approval(), requester, &asked, &given_tools)?;
        (plan, Some(tools))
    };
    if let Some(index) = overridden {
        tool_overrides_can_be_stored(&format!("agents[{index}].tool_overrides"))?;
    }
    within_body_limit(NormalizedRequest {
        request: IdentityRequest {
            requester: requester.requester.clone(),
            proposer: envelope.proposer,
            source_evidence: envelope.source_evidence,
            action: RequestAction::Create { identities },
            consequences,
        },
        plan,
        tools_right_at: right_asked.map(|index| format!("agents[{index}].tool_overrides")),
        tools_outcome,
    })
}

/// The identities of a create that are given tool overrides, as the rules
/// select them: of `targets`, which holds one target for each of
/// `identities`, in their order, the ones whose identity is given a set.
/// Every judgment of a create asks here: the one made when it is asked
/// for, and the one made when a held create is carried out.
pub(crate) fn created_with_tools<'t>(
    identities: &[CreatedSpec],
    targets: &[PlanTarget<'t>],
) -> Vec<PlanTarget<'t>> {
    identities
        .iter()
        .zip(targets)
        .filter(|(created, _)| !created.tool_overrides.is_inherit())
        .map(|(_, target)| *target)
        .collect()
}

/// Refuse a request whose tool overrides, at its member `field`, the
/// identity store's row cannot hold: `unsupported`
/// ([`TOOL_OVERRIDES_NOT_STORED`]). Asked last, once the request's own
/// refusals and the host's rules have had their say, so that nothing is
/// held for a decision, and nothing committed, for an override that could
/// not be stored.
fn tool_overrides_can_be_stored(field: &str) -> Result<(), IdentityRefusal> {
    if row_holds_tool_overrides() {
        return Ok(());
    }
    Err(refused(
        IdentityRefusalKind::Unsupported {
            feature: TOOL_OVERRIDES_NOT_STORED.to_owned(),
        },
        field,
    ))
}

/// The identity a change of one identity names (an update, a removal, an
/// archive, an unarchive or an adoption): the entry's, at the spec the
/// requester read, by its digest. An agent never changes its own identity;
/// who created the identity is never asked.
fn check_entry(
    requester: &Requester,
    entry: &IdentityEntryFacts,
    identity: &str,
    expected_spec_digest: &Sha256Digest,
) -> Result<(), IdentityRefusal> {
    if identity != entry.identity {
        return Err(refused(
            IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Conflicting,
            },
            "name",
        ));
    }
    if requester.agent_identity() == Some(entry.identity.as_str()) {
        return Err(IdentityRefusal::new(IdentityRefusalKind::SelfChangeRefused));
    }
    if *expected_spec_digest != entry.spec_digest {
        return Err(refused(
            IdentityRefusalKind::StaleSpec {
                current_digest: entry.spec_digest.clone(),
                current_revision: entry.revision,
            },
            "expected_spec_digest",
        ));
    }
    Ok(())
}

/// The identity an entry names, as the approval rules select it now.
fn entry_target(entry: &IdentityEntryFacts) -> PlanTarget<'_> {
    PlanTarget {
        identity: &entry.identity,
        profile: &entry.profile,
        authority_labels: &entry.authority_labels,
    }
}

/// Normalize an update of the identity `entry`, whatever it changes: one
/// that touches change classes ([`NormalizedUpdate::Classes`], with what
/// the rules for a change of tools gave where it changes the identity's
/// tools too), or one that changes the identity's tools alone
/// ([`NormalizedUpdate::ToolsAlone`]), which no change class names and the
/// rules for a change of tools alone plan.
pub fn normalize_any_update(
    policy: &IdentityCreationPolicy,
    context: &RequestContext<'_>,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    spec: &UpdateIdentitySpec,
) -> Result<NormalizedUpdate, IdentityRefusal> {
    let requester = context.requester;
    check_envelope(&requester.requester, &envelope)?;
    check_entry(
        &requester.requester,
        entry,
        &spec.identity,
        &spec.expected_spec_digest,
    )?;
    let normalized = update_body(policy, context, envelope, entry, spec)?;
    if let Some(change) = &spec.set.model {
        change.check_offer(policy, &requester.requester, &entry.profile)?;
    }
    Ok(normalized)
}

/// A committed request's original digest is normally stale by the time its
/// caller retries it. Compare the requested selection with the receipt using
/// the submitted digest, never by relabelling the current row as the old one.
/// This path returns no plan or request that could be used for a write.
pub(super) fn replay_update_digest(
    policy: &IdentityCreationPolicy,
    context: &RequestContext<'_>,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    spec: &UpdateIdentitySpec,
) -> Option<Sha256Digest> {
    let change: NormalizedChange = update_body(policy, context, envelope, entry, spec)
        .ok()?
        .into();
    change.request().request_digest().ok()
}

fn update_body(
    policy: &IdentityCreationPolicy,
    context: &RequestContext<'_>,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    spec: &UpdateIdentitySpec,
) -> Result<NormalizedUpdate, IdentityRefusal> {
    let requester = context.requester;
    let UpdateSetSpec {
        profile,
        model,
        addressability,
        runtime_mode_override,
        display_name,
        additional_instructions,
        context: new_context,
        descriptive_labels,
        authority_fields,
        peers_add,
        peers_remove,
        tool_overrides: new_tool_overrides,
        presentation_group,
        clear_presentation_group,
        labels_removed_only,
    } = &spec.set;
    if model.is_some() && profile.is_some() {
        return Err(refused(
            IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Conflicting,
            },
            "set.profile",
        )
        .with_detail("Change the profile and the model in separate requests."));
    }
    if *clear_presentation_group && presentation_group.is_some() {
        return Err(refused(
            IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Conflicting,
            },
            "set.clear_presentation_group",
        ));
    }
    // The overrides are replaced whole: an update that names the ones the
    // identity holds already changes nothing of them.
    let tool_overrides = match new_tool_overrides {
        Some(overrides) => {
            tools_change_standing(requester, "set.tool_overrides")?;
            let overrides = overrides.normalized(&requester.requester, "set.tool_overrides")?;
            (overrides != entry.tool_overrides).then_some(overrides)
        }
        None => None,
    };
    let profile = match profile {
        Some(to) => {
            mob_profile(context, to, "set.profile")?;
            (to.as_str() != entry.profile).then(|| ProfileChange {
                from: ProfileName::from(entry.profile.as_str()),
                to: to.clone(),
            })
        }
        None => None,
    };
    let new_context = given_context(new_context.as_ref(), "set.context")?;
    if let Some(labels) = descriptive_labels {
        // The labels are replaced whole, so a reserved label the identity
        // carries is in the new set exactly when the update leaves it: one
        // the update drops or changes is refused, and one it leaves as it
        // is stays the identity's, checked no further.
        if let Some(dropped) = entry.labels.keys().find(|key| {
            policy.is_reserved_label(key)
                && policy.authority_field(key).is_none()
                && !labels.contains_key(*key)
        }) {
            return Err(refused(
                IdentityRefusalKind::ReservedKey {
                    key: dropped.clone(),
                },
                "set.labels",
            ));
        }
        for (key, value) in labels {
            if policy.is_reserved_label(key) && entry.labels.get(key) == Some(value) {
                continue;
            }
            descriptive_label(policy, key, value, "set.labels")?;
        }
    }
    let mut consequences = BTreeSet::new();
    if let Some(fields) = authority_fields {
        for (key, value) in fields {
            if is_meta_label(key) {
                return Err(refused(
                    IdentityRefusalKind::ReservedKey { key: key.clone() },
                    "set.labels",
                ));
            }
            if !policy
                .authority_field(key)
                .is_some_and(|rule| rule.allows(value))
            {
                return Err(refused(
                    IdentityRefusalKind::AuthorityFieldInvalid { key: key.clone() },
                    "set.labels",
                ));
            }
            consequences.insert(Consequence::new(
                &entry.identity,
                ConsequenceEffect::AuthorityField {
                    key: key.clone(),
                    value: value.clone(),
                },
            ));
        }
    }
    let peers_remove: BTreeSet<String> = peers_remove.iter().cloned().collect();
    if let Some(index) = peers_add
        .iter()
        .position(|peer| peers_remove.contains(peer))
    {
        return Err(refused(
            IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Conflicting,
            },
            format!("peers_add[{index}]"),
        ));
    }
    let no_batch = BTreeMap::new();
    let scope = PeerScope {
        batch: &no_batch,
        existing: context.peers,
    };
    let (peers_add, peers_need_approval) = peer_edges(
        policy,
        &scope,
        &entry.identity,
        peers_add,
        "peers_add",
        &mut consequences,
    )?;
    let updated = UpdatedSpec {
        presentation_group: normalized_presentation_group(
            presentation_group.as_deref(),
            "set.presentation_group",
        )?,
        clear_presentation_group: *clear_presentation_group,
        identity: entry.identity.clone(),
        expected_spec_digest: spec.expected_spec_digest.clone(),
        profile,
        model: model.clone(),
        addressability: *addressability,
        runtime_mode_override: *runtime_mode_override,
        display_name: display_name.clone(),
        additional_instructions: additional_instructions.clone(),
        context: new_context,
        descriptive_labels: descriptive_labels.clone(),
        authority_fields: authority_fields.clone(),
        peers_add,
        peers_remove,
        tool_overrides,
    };
    // An update that carries the overrides the identity's record holds is
    // a change of tools as it leaves the identity: the requester's
    // standing for one is asked, as for an update that names them, and
    // the rules for a change of tools are asked there (below).
    let carries_tools = updated.carries_tools(&entry.tool_overrides);
    if carries_tools {
        tools_change_standing(requester, updated.carrying_field(*labels_removed_only))?;
    }
    // An update that names tool overrides, or carries the set, is a change
    // of the identity's tools: where the requester's call has a view, the
    // view is asked the requester's right on the identity as its record
    // stands and as the update leaves it, before the rules are asked. So
    // is every change of the labels of an identity whose record holds a
    // set, whichever labels they are: a view gives a right by any label,
    // and an update must not leave a set standing where its requester
    // would have no right, nor move an identity it has no right on out
    // from under a rule. (The rules for a change of tools are asked of a
    // move and of a change of authority fields only, as before.) An
    // update that leaves the identity with no overrides at all (a reset)
    // leaves no set to stand anywhere: it is asked of the identity as it
    // is only, as the rules for a change of tools are for a reset, so a
    // move together with a reset is one step.
    let relabels_a_holder = (updated.descriptive_labels.is_some()
        || updated.authority_fields.is_some())
        && !entry.tool_overrides.is_inherit();
    let mut tools_right_at = None;
    if new_tool_overrides.is_some() || carries_tools || relabels_a_holder {
        let field = if new_tool_overrides.is_some() {
            "set.tool_overrides"
        } else {
            updated.carrying_field(*labels_removed_only)
        };
        let labels_left =
            updated.labels_left(&entry.labels, |key| policy.authority_field(key).is_some());
        let before_and_after = [
            ToolsAgent {
                name: &entry.identity,
                profile: &entry.profile,
                labels: &entry.labels,
            },
            ToolsAgent {
                name: &entry.identity,
                profile: updated
                    .profile
                    .as_ref()
                    .map_or(entry.profile.as_str(), |change| change.to.as_str()),
                labels: &labels_left,
            },
        ];
        let left_with_none = updated
            .tool_overrides
            .as_ref()
            .unwrap_or(&entry.tool_overrides)
            .is_inherit();
        let asked = if left_with_none {
            &before_and_after[..1]
        } else {
            &before_and_after[..]
        };
        tools_change_right(requester, asked, field)?;
        tools_right_at = Some(field.to_owned());
    }
    let classes = updated.change_classes();
    // Whether the update changes the identity's tools, and for which of
    // its targets the rules for a change of tools are asked.
    let tools = updated.tools_targets(&entry.tool_overrides);
    if classes.is_empty() && tools.is_none() {
        return Err(refused(
            IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Empty,
            },
            "set",
        ));
    }
    let authority_field = updated
        .authority_fields
        .as_ref()
        .and_then(|fields| fields.keys().next().cloned());
    // The rules select the identity both as it is and as the update leaves
    // it, so a rule for either governs the update.
    let after = PlanTarget {
        identity: &entry.identity,
        profile: updated
            .profile
            .as_ref()
            .map_or(entry.profile.as_str(), |change| change.to.as_str()),
        authority_labels: updated
            .authority_fields
            .as_ref()
            .unwrap_or(&entry.authority_labels),
    };
    let targets = [entry_target(entry), after];
    let asked = PlanRequest {
        classes: &classes,
        targets: &targets,
        raise: peers_need_approval,
        authority_field: authority_field.as_deref(),
    };
    // An update that changes tools and touches no class is planned by the
    // rules for a change of tools alone, and names no class; one that does
    // both gets the stricter of what the two give; one that changes no
    // tools is planned as it always was.
    let plan = match (classes.is_empty(), tools) {
        (true, Some(tools)) => Planned::ToolsAlone(plan_tools_approval(
            policy.approval(),
            requester,
            tools.of(&targets),
        )?),
        (false, Some(tools)) => {
            let (plan, tools) =
                plan_approval_with_tools(policy.approval(), requester, &asked, tools.of(&targets))?;
            Planned::Classes(plan, Some(tools))
        }
        (_, None) => Planned::Classes(plan_approval(policy.approval(), requester, &asked)?, None),
    };
    // Returning the identity to its profile stores nothing, so only an
    // update that leaves it with an override asks the store.
    if updated
        .tool_overrides
        .as_ref()
        .is_some_and(|overrides| !overrides.is_inherit())
    {
        tool_overrides_can_be_stored("set.tool_overrides")?;
    }
    let request = IdentityRequest {
        requester: requester.requester.clone(),
        proposer: envelope.proposer,
        source_evidence: envelope.source_evidence,
        action: RequestAction::Update(Box::new(updated)),
        consequences,
    };
    request_within_body_limit(&request)?;
    Ok(match plan {
        Planned::Classes(plan, tools_outcome) => NormalizedUpdate::Classes(NormalizedRequest {
            request,
            plan,
            tools_right_at,
            tools_outcome,
        }),
        Planned::ToolsAlone(plan) => NormalizedUpdate::ToolsAlone(NormalizedToolsUpdate {
            request,
            plan,
            tools_right_at,
        }),
    })
}

/// The plan of an update: under its change classes, with what the rules
/// for a change of tools gave where it changes tools too, or under those
/// rules alone.
enum Planned {
    /// It touches at least one change class.
    Classes(ApprovalPlan, Option<ApprovalKind>),
    /// It changes tools and touches no class.
    ToolsAlone(ToolsApprovalPlan),
}

/// The feature an update is refused `unsupported` with by
/// [`normalize_update`] where it changes an agent's tools and touches no
/// change class: its normal form names no class, so it is no
/// [`NormalizedRequest`]. [`normalize_any_update`] normalizes it.
pub const TOOLS_ALONE_HAS_ITS_OWN_NORMAL_FORM: &str = "tools_alone_has_its_own_normal_form";

/// Normalize an update of the identity `entry` that touches at least one
/// change class. An update that changes the identity's tools and touches
/// no class has a normal form of its own type and is refused here,
/// `unsupported` ([`TOOLS_ALONE_HAS_ITS_OWN_NORMAL_FORM`]), once every
/// other refusal of the request and of the rules has had its say:
/// [`normalize_any_update`] normalizes every update.
pub fn normalize_update(
    policy: &IdentityCreationPolicy,
    context: &RequestContext<'_>,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    spec: &UpdateIdentitySpec,
) -> Result<NormalizedRequest, IdentityRefusal> {
    match normalize_any_update(policy, context, envelope, entry, spec)? {
        NormalizedUpdate::Classes(normalized) => Ok(normalized),
        NormalizedUpdate::ToolsAlone(_) => Err(refused(
            IdentityRefusalKind::Unsupported {
                feature: TOOLS_ALONE_HAS_ITS_OWN_NORMAL_FORM.to_owned(),
            },
            "set.tool_overrides",
        )),
    }
}

/// Normalize a removal of the identity `entry`.
pub fn normalize_remove(
    policy: &IdentityCreationPolicy,
    requester: &RequesterFacts,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    spec: &RemoveIdentitySpec,
) -> Result<NormalizedRequest, IdentityRefusal> {
    check_envelope(&requester.requester, &envelope)?;
    check_entry(
        &requester.requester,
        entry,
        &spec.identity,
        &spec.expected_spec_digest,
    )?;
    let classes = BTreeSet::from([ChangeClass::Remove]);
    let targets = [entry_target(entry)];
    let plan = plan_approval(
        policy.approval(),
        requester,
        &PlanRequest {
            classes: &classes,
            targets: &targets,
            raise: false,
            authority_field: None,
        },
    )?;
    within_body_limit(NormalizedRequest {
        request: IdentityRequest {
            requester: requester.requester.clone(),
            proposer: envelope.proposer,
            source_evidence: envelope.source_evidence,
            action: RequestAction::Remove {
                identity: entry.identity.clone(),
                expected_spec_digest: spec.expected_spec_digest.clone(),
            },
            consequences: BTreeSet::new(),
        },
        plan,
        tools_right_at: None,
        tools_outcome: None,
    })
}

/// One identity as a whole, changed by a request of one change class: what
/// a removal, an archive, an unarchive and an adoption share.
fn normalize_whole_identity(
    policy: &IdentityCreationPolicy,
    requester: &RequesterFacts,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    named: (&str, &Sha256Digest),
    class: ChangeClass,
    action: RequestAction,
) -> Result<NormalizedRequest, IdentityRefusal> {
    check_envelope(&requester.requester, &envelope)?;
    check_entry(&requester.requester, entry, named.0, named.1)?;
    let classes = BTreeSet::from([class]);
    let targets = [entry_target(entry)];
    let plan = plan_approval(
        policy.approval(),
        requester,
        &PlanRequest {
            classes: &classes,
            targets: &targets,
            raise: false,
            authority_field: None,
        },
    )?;
    within_body_limit(NormalizedRequest {
        request: IdentityRequest {
            requester: requester.requester.clone(),
            proposer: envelope.proposer,
            source_evidence: envelope.source_evidence,
            action,
            consequences: BTreeSet::new(),
        },
        plan,
        tools_right_at: None,
        tools_outcome: None,
    })
}

/// Normalize an archive of the identity `entry`, under the rules of the
/// `archive` change class. An agent never archives its own identity.
pub fn normalize_archive(
    policy: &IdentityCreationPolicy,
    requester: &RequesterFacts,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    spec: &ArchiveIdentitySpec,
) -> Result<NormalizedRequest, IdentityRefusal> {
    normalize_whole_identity(
        policy,
        requester,
        envelope,
        entry,
        (&spec.identity, &spec.expected_spec_digest),
        ChangeClass::Archive,
        RequestAction::Archive {
            identity: entry.identity.clone(),
            expected_spec_digest: spec.expected_spec_digest.clone(),
        },
    )
}

/// Normalize an unarchive of the identity `entry`, under the rules of the
/// `archive` change class.
pub fn normalize_unarchive(
    policy: &IdentityCreationPolicy,
    requester: &RequesterFacts,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    spec: &UnarchiveIdentitySpec,
) -> Result<NormalizedRequest, IdentityRefusal> {
    normalize_whole_identity(
        policy,
        requester,
        envelope,
        entry,
        (&spec.identity, &spec.expected_spec_digest),
        ChangeClass::Archive,
        RequestAction::Unarchive {
            identity: entry.identity.clone(),
            expected_spec_digest: spec.expected_spec_digest.clone(),
        },
    )
}

/// Normalize an adoption of the identity `entry`, under the rules of the
/// `adopt` change class.
pub fn normalize_adopt(
    policy: &IdentityCreationPolicy,
    requester: &RequesterFacts,
    envelope: RequestEnvelope,
    entry: &IdentityEntryFacts,
    spec: &AdoptIdentitySpec,
) -> Result<NormalizedRequest, IdentityRefusal> {
    // An adoption gives the name its record: a name no create may take is
    // not released from configuration under it either.
    check_name(&spec.identity, "name")?;
    normalize_whole_identity(
        policy,
        requester,
        envelope,
        entry,
        (&spec.identity, &spec.expected_spec_digest),
        ChangeClass::Adopt,
        RequestAction::Adopt {
            identity: entry.identity.clone(),
            expected_spec_digest: spec.expected_spec_digest.clone(),
        },
    )
}
