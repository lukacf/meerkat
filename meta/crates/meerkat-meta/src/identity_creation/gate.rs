//! The family's implementation over the host's rules: the launch policy
//! attached, a request normalized for its requester, the host's own check,
//! the consent its rule gives, and the commit through the executor seam.
//!
//! [`IdentityGate`] is the one implementation of [`IdentityFamily`]. A
//! launch builds it once, when its identity runtime is installed, and
//! attaches it to that runtime ([`IdentityFamilySlot`]); every surface (the
//! host methods, the Console, the agents' identity tools) calls it there.
//! Building it reads nothing and starts nothing.
//!
//! The launch's identity policy is one fact inside it. A launch without
//! one, or with one whose `enabled` is false, serves the family's reads
//! (list, get, operation, directory) and refuses every change and every
//! plan `change_denied`, with a detail that says the launch gives no
//! identity creation policy; its directory answers every entry not
//! allowed, and says of every profile that the launch has no policy. The
//! slot says which of the two a launch is
//! ([`IdentityFamilySlot::changes_enabled`]): the agents' identity tools are
//! mounted, the Console offers changes and a decision is driven exactly
//! when it is true.
//!
//! One change goes through, in this order. Every change also has the mob's
//! owed seats driven again, so an agent whose first message did not start
//! is seated with no restart; that drive runs beside the change, one at a
//! time, and the change's answer never waits for it (a seat can take as
//! long as an agent's start). An agent's change, plan, withdrawal, list, get
//! and directory, and anyone's change or plan that names peers, judge by
//! the mob's record of the members private to a person, and first wait for
//! the reads that record owes, within the bound a control request waits for
//! them (`MEMBERS_APART_READ_WAIT`): a mob its host loads at its first use
//! is read just after it is built, and a call can be the request that
//! loaded it. Reads still owed at the bound leave a member the record
//! cannot tell on the closed side. No other call asks the record, and none
//! waits:
//! 1. the requester: a member private to a person asks for no change
//!    (`private_requester`), whatever its transport said of it;
//! 2. the operation: one that committed answers its outcome again and
//!    writes nothing; under another change it is `operation_reused`;
//! 3. the agents the change names, read once: the spec each one's record
//!    holds, its digest, its profile and its authority labels;
//! 4. normalization against the policy, which gives the request's plan:
//!    each change class the request touches is judged by its own rules, and
//!    the strictest outcome applies to the request. No rule means deny;
//! 5. an agent its host configures takes no run-time change but its
//!    adoption (`owner_read_only`);
//! 6. the host's own check of the normalized request
//!    (`validation_refused`);
//! 7. the outcome: `allow` commits through the seam at once; a change
//!    that needs a person's approval is held as a durable decision
//!    ([`IdentityDecisions`]) and answers `pending_decision`. The same
//!    operation asked again answers the decision as it stands; once a
//!    person approved it, the decisions' driver commits it through the same
//!    seam. The driver runs exactly while the launch serves changes. A
//!    create under a taken name that its requester is shown is refused
//!    `name_taken` before it is held, and the plan of a create that would
//!    be held is refused the same way; every other taken name, and the
//!    name of a create the rules allow at once, is Core's to refuse when
//!    the change commits.
//!
//! A person's approval is evidence, never authority over the launch's
//! policy: when a decided change is carried out, the policy the launch has
//! then is asked again for the change, and one that denies it now refuses
//! it `change_denied` with nothing executed ([`DecidedExecutor`]).
//!
//! Whoever commits a change (the gate at once, the driver after a
//! decision), the launch's executor then has the identity runtime register
//! each agent the change wrote from its record.
//!
//! A caller names only the peers it may see. A surface whose callers see
//! some of the mob's agents (the Console, under its access rules) asks the
//! slot for the family as that caller sees it
//! ([`IdentityFamilySlot::seen_by`]); a peer the caller may not see, like a
//! member private to a person, is handed to normalization with no facts,
//! so it is answered exactly as a name no agent holds (`peer_unknown`) and
//! never as `peer_not_allowed`.
//!
//! A read reads the same records and wakes nothing: an agent's member is
//! read from the state the mob last published, and its record from the
//! identity store or the identity runtime's registration.
//!
//! An agent of a profile the policy says its host prepares
//! (`preparation.<profile>.mode: "required"`) is committed pending its
//! preparation: Core holds it with no member, and it runs nothing and wakes
//! nothing. The host's operator settles the preparation
//! ([`IdentityFamily::settle_preparation`]), which is Core's settle through
//! the seam and no rule of the policy's: nobody else settles one. A host
//! that gives up on such an agent removes it, as any agent is removed.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock, Weak};

use async_trait::async_trait;
use meerkat_core::approval::decision::DecisionPrincipalKey;
use meerkat_mob::{
    CreatedIdentityObservation, CreatedIdentitySpec, EntryStanding, IdentityChangeConsent,
    IdentityChangeKind, IdentityChangeReceipt, IdentityChangeRefusal, IdentityChangeRequester,
    IdentityEntered, IdentityEntryOrigin, IdentityEntryRead, IdentityEntryView,
    IdentityPolicyOutcome, MobError, MobHandle, UnseatedEntryCause,
};

use crate::durable_decisions::DecisionExecutorDriver;
use crate::identity_first::runtime::instruction_origin::{
    GatewayInstructionWriter, InstructionMessageRef, begin_instruction_edit,
};
use crate::identity_first::{AgentIdentity, DurableAgentSpec, IdentityRuntime};

use super::approval::{
    PlanRefused, PlanRequest, PlanTarget, PlannedOutcome, ToolsApprovalPlan, plan_approval,
    plan_approval_told, plan_approval_with_tools, plan_tools_approval,
};
use super::config::{ChangeClass, PreparationMode, RequesterKind};
use super::consequences::{ConsequenceHook, ConsequenceLine, HookRefusal, host_consequences_of};
use super::decided::{
    HeldChangeHost, HeldIdentityChange, HeldTarget, IdentityDecisionNotices, IdentityDecisions,
};
use super::digest::Sha256Digest;
use super::executor::{
    AgentSpecs, ChangeCommit, ChangeCommitted, ChangeRequester, CoreChangeExecutor, ExecutorError,
    IdentityChangeExecutor, InstructionStep, OwnedMobs, committed_outcome, consent_of_outcome,
    move_into_prepared_profile, owned_mobs_unread, refusal_of_error, refused_while_owning_mobs,
    row_spec, whole_change_grant_refusal,
};
use super::executor::{InstructionCapture, PreparationSettle, capture_unavailable};
use super::family::SettlePreparationCall;
use super::family::{
    AgentEntered, AgentPage, AgentProvenance, AgentReadiness, AgentRecord, AgentSummary,
    ChangePlan, ChangesHold, ChangesHoldRequest, ConsentSummary, DirectoryCause, DirectoryPage,
    DirectoryPeer, DirectoryProfile, DirectoryRequester, DirectoryVerdict, GetAgent,
    IdentityChangeCall, IdentityChangeSpec, IdentityFamily, IdentityRead, IdentityReadAnswer,
    ListAgents, OperationState, ReadDirectory, ToolsChangePlan, UpdateAgent, WithdrawRequest,
    Withdrawn,
};
use super::operation::OperationId;
use super::outcome::IdentityOutcome;
use super::policy::IdentityCreationPolicy;
use super::refusal::{
    IdentityRefusal, IdentityRefusalKind, RequestProblem, TOOLS_CHANGE_WORD, ValidationRefusal,
};
use super::render::render_v1;
use super::request::{
    IdentityEntryFacts, IdentityRequest, NormalizedChange, PeerFacts, PeerVerdict, RequestAction,
    RequestContext, Requester, RequesterFacts, core_member_name, created_with_tools, evaluate_peer,
    identity_name_of_member, normalize_adopt, normalize_any_update, normalize_archive,
    normalize_create, normalize_remove, normalize_unarchive,
};
use super::schedules::{AgentSchedules, ScheduleEffect, SchedulesFollowed};
use super::tool_overrides::{
    AgentToolOverrides, TOOL_CHOICES_NOT_TAKEN, TOOL_GRANT_REQUIRED, TOOL_OVERRIDES_BY_AN_AGENT,
    TOOL_OVERRIDES_NOT_STORED, TOOL_OVERRIDES_OF_A_PLACED_AGENT, ToolFamily, ToolOverridesRequest,
    ToolsBySurface, ToolsFit, ToolsView, profile_tools, row_holds_tool_overrides,
    row_tool_overrides,
};
use super::tools_read::{
    Mounted, REMOVAL_NOT_SUPPORTED, ReadTools, ToolsChange, ToolsChangeRefusal, ToolsPage,
    UnitFacts, entry_reason, family_units, without_choices,
};

/// The most agents one page of a list or of the directory names.
const PAGE_MAX: usize = 100;

/// The operations the mob's held changes keep open, by the agent each
/// names ([`IdentityDecisions::open_operations`]).
type HeldOperations = BTreeMap<String, Vec<OperationId>>;

/// The `unsupported` feature of a create that gives a first message in a
/// mob whose runtime is governed.
pub const FIRST_MESSAGE_IN_GOVERNED_REALM: &str = "first_message_in_governed_realm";

/// The family of changes and reads of one mob's long-term agents, once its
/// launch attached it: a launch attaches one whenever it has an identity
/// runtime. The mob's identity runtime holds the slot, and every surface
/// reads it at each call: a holder built before the family exists (an
/// agent's tool surface) sees it once it is attached. Empty before that, and
/// again once the mob stopped.
#[derive(Clone, Default)]
pub struct IdentityFamilySlot(Arc<RwLock<Option<AttachedFamily>>>);

/// The attached family, and whether its launch serves changes.
#[derive(Clone)]
struct AttachedFamily {
    family: Arc<dyn IdentityFamily>,
    changes_enabled: bool,
    /// The family when it is the launch's own gate: what a caller that sees
    /// some of the mob's agents is given a view of.
    gate: Option<Arc<IdentityGate>>,
}

/// The attached family as one caller calls it, with whether it is the
/// launch's own: what one read of the slot answers
/// ([`IdentityFamilySlot::for_a_caller`]).
pub(crate) struct ServedFamily {
    /// The family, as the caller calls it.
    pub(crate) family: Arc<dyn IdentityFamily>,
    /// Whether it is the launch's own, which alone is handed the caller's
    /// view.
    pub(crate) launchs_own: bool,
}

/// How this one request binds its authenticated editor to the source.
/// The operator remains the editor on stdio. The archive attests the speaker.
#[derive(Clone, Copy)]
pub(crate) enum InstructionEditor {
    ConsoleAuthor,
    StdioOperator,
}

/// Keep the runtime and original on the request side of the executor
/// seam. A shared executor has no dependency on a gateway or its state.
struct GatewayCapture {
    editor: InstructionEditor,
    runtime: crate::MobRuntime,
    source: InstructionMessageRef,
    writer: Arc<dyn GatewayInstructionWriter>,
}

#[async_trait]
impl InstructionCapture for GatewayCapture {
    fn admits(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        call: &IdentityChangeCall,
    ) -> bool {
        self.runtime.handle().actor_task_watch().observes(mob)
            && self.editor.permits(&self.source.speaker, requester, call)
    }

    async fn reserve(&self, update: &meerkat_mob::StoreOwnedIdentityUpdate) -> bool {
        begin_instruction_edit(&self.runtime, update, &self.source, self.writer.as_ref())
            .await
            .is_some()
    }

    async fn refused(&self) {
        self.writer.refused().await;
    }

    async fn committed(&self, receipt: &IdentityChangeReceipt) -> bool {
        self.writer.committed(receipt).await
    }
}

/// Which of the mob's agents the caller of a call may see, and whose tools
/// its surface lets it change. A change that names a peer its caller may
/// not see is answered as if no agent had the name.
pub trait PeerVisibility: Send + Sync {
    /// Whether the caller may see the agent `name`.
    fn sees(&self, name: &str) -> bool;

    /// Whether the caller is one its host shows every agent of the mob (an
    /// administrator of the runtime): a refusal may then say what holds a
    /// name. A view says so itself; by default it does not.
    fn sees_every_agent(&self) -> bool {
        false
    }

    /// Whether the caller may see the agent `name` as its own record reads
    /// it: an agent of the profile `profile` that carries `labels`. The
    /// family asks it of every agent it read for a caller, after
    /// [`Self::sees`] admitted the name, so that a rule about an agent's
    /// profile or labels is decided on the agent's own record, whether or
    /// not a member is seated for it. The default decides by the name
    /// alone.
    fn sees_record(&self, name: &str, profile: &str, labels: &BTreeMap<String, String>) -> bool {
        let _ = (profile, labels);
        self.sees(name)
    }

    /// Whether the caller's surface lets it change the tools of the agent
    /// `name` as this record reads it: an agent of the profile `profile`
    /// that carries `labels`. The family asks it of every change of an
    /// agent's tools a caller with a view asks for, before the host's
    /// rules are asked: of the agent as its record stands and as an update
    /// would leave it, and of each agent a create would make with tool
    /// overrides. The read of an agent's tools says it of the agent it
    /// names. A view that judges no such right admits every agent (the
    /// default): a surface that refuses its caller every change of tools
    /// says so itself.
    fn may_change_tools(
        &self,
        name: &str,
        profile: &str,
        labels: &BTreeMap<String, String>,
    ) -> bool {
        let _ = (name, profile, labels);
        true
    }

    /// Whether the caller's surface gives it the single tool `unit` to add
    /// to the agent `name` as this record reads it: asked of each tool a
    /// change adds to an agent's record, on a surface that judges by its
    /// caller's right. A view that names no units gives none (the
    /// default): a tool is added only where a rule of the caller lists it.
    fn may_assign_tool(
        &self,
        name: &str,
        profile: &str,
        labels: &BTreeMap<String, String>,
        unit: &str,
    ) -> bool {
        let _ = (name, profile, labels, unit);
        false
    }
}

impl IdentityFamilySlot {
    /// Attach `family`, of a launch whose identity policy is present and
    /// enabled: every surface of the mob calls it from now on, and it
    /// serves changes.
    pub fn attach(&self, family: Arc<dyn IdentityFamily>) {
        self.set(family, true);
    }

    /// Attach `family`, of a launch without an enabled identity policy:
    /// every surface of the mob reads through it, and it refuses every
    /// change.
    pub fn attach_reads(&self, family: Arc<dyn IdentityFamily>) {
        self.set(family, false);
    }

    fn set(&self, family: Arc<dyn IdentityFamily>, changes_enabled: bool) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(AttachedFamily {
            family,
            changes_enabled,
            gate: None,
        });
    }

    /// Attach the launch's own gate, which serves changes when
    /// `changes_enabled`.
    pub(crate) fn attach_gate(&self, gate: Arc<IdentityGate>, changes_enabled: bool) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(AttachedFamily {
            family: Arc::clone(&gate) as Arc<dyn IdentityFamily>,
            changes_enabled,
            gate: Some(gate),
        });
    }

    /// The attached family, if any.
    pub fn get(&self) -> Option<Arc<dyn IdentityFamily>> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|attached| Arc::clone(&attached.family))
    }

    /// The attached family as a caller that sees the agents `seen` admits
    /// calls it: a peer that caller may not see is answered as a name no
    /// agent holds. A family that is not the launch's own (one another
    /// composition attached) is returned as it is.
    pub fn seen_by(&self, seen: Arc<dyn PeerVisibility>) -> Option<Arc<dyn IdentityFamily>> {
        self.for_a_caller(Some(seen)).map(|served| served.family)
    }

    /// The attached family as one caller calls it, with whether it is the
    /// launch's own, from ONE read of the slot: the two are one fact of
    /// what is attached at that moment, so a family attached in between
    /// can never be paired with the other's kind. A surface takes both
    /// from here for the whole of a request.
    ///
    /// The launch's own family is the one a caller's view of the mob is
    /// handed to (`seen`, when the caller has one), and so the one that
    /// asks a caller's right on an agent's tools. A family another
    /// composition attached is returned as it is, with no view, and is
    /// told nothing of its caller's surface: a surface judges no change of
    /// tools by right for it.
    pub(crate) fn for_a_caller(
        &self,
        seen: Option<Arc<dyn PeerVisibility>>,
    ) -> Option<ServedFamily> {
        let attached = self
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()?;
        Some(match (attached.gate, seen) {
            (Some(gate), Some(seen)) => ServedFamily {
                family: Arc::new(gate.seen_by(seen)) as Arc<dyn IdentityFamily>,
                launchs_own: true,
            },
            (Some(_), None) => ServedFamily {
                family: attached.family,
                launchs_own: true,
            },
            (None, _) => ServedFamily {
                family: attached.family,
                launchs_own: false,
            },
        })
    }

    /// The gateway binds a selection only to a private copy of this
    /// request's gate and executor. The shared gate, other callers and
    /// driver of held changes can never see or inherit the writer.
    pub(crate) fn for_instruction_edit(
        &self,
        editor: InstructionEditor,
        seen: Option<Arc<dyn PeerVisibility>>,
        runtime: crate::MobRuntime,
        source: InstructionMessageRef,
        writer: Arc<dyn GatewayInstructionWriter>,
    ) -> Option<ServedFamily> {
        let mut gate = self
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|attached| attached.changes_enabled)?
            .gate
            .clone()?;
        let view = Arc::make_mut(&mut gate);
        view.seen = seen;
        Arc::make_mut(&mut view.executor).core.capture = Some(Arc::new(GatewayCapture {
            editor,
            runtime,
            source,
            writer,
        }));
        Some(ServedFamily {
            family: gate,
            launchs_own: true,
        })
    }

    /// Whether the launch serves changes of its agents: true exactly when a
    /// family is attached and the launch's identity policy is present and
    /// enabled.
    pub fn changes_enabled(&self) -> bool {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|attached| attached.changes_enabled)
    }

    /// The holder of the changes of this mob's agents that a person
    /// decides, when the attached family is the launch's own gate and it
    /// holds changes: what the host's one driver carries a held change of
    /// this mob out through.
    pub(crate) fn held_changes(&self) -> Option<IdentityDecisions> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|attached| attached.gate.as_ref())
            .and_then(|gate| gate.decisions.clone())
    }

    /// Detach the family: the mob stopped.
    pub fn clear(&self) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl std::fmt::Debug for IdentityFamilySlot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IdentityFamilySlot")
            .field("attached", &self.get().is_some())
            .field("changes_enabled", &self.changes_enabled())
            .finish()
    }
}

/// The host's own hooks on a normalized request: its check, and its
/// consequence lines. A native host composition gives both
/// (`GatewayHostComposition::validate_identity_request` and
/// `identity_consequences`); a launch without one checks nothing and states
/// no line.
pub trait IdentityHostHooks: Send + Sync {
    /// The host's own check of `request`, run before anything is committed
    /// or held. A refusal reaches the requester as `validation_refused`,
    /// the host's reason quoted.
    fn validate(&self, request: &IdentityRequest) -> Result<(), ValidationRefusal>;

    /// The host's consequence lines for `request`: the same request gives
    /// the same lines.
    fn consequences(&self, request: &IdentityRequest) -> Result<Vec<ConsequenceLine>, HookRefusal>;
}

/// Who each member of the mob is private to, as the gate asks it: a member
/// private to a person asks for no change of agents.
#[async_trait]
pub(crate) trait PrivateMembers: Send + Sync {
    /// Whether the member `member` of the mob `mob_id` is private to a
    /// person.
    fn is_private(&self, mob_id: &str, member: &str) -> bool;

    /// Wait, within a bound the record gives, for the reads an answer about
    /// a member of the mob `mob_id` must not come before. The family asks
    /// [`Self::is_private`] after it, whether the reads landed or not.
    async fn owed_reads_awaited(&self, mob_id: &str);
}

#[async_trait]
impl PrivateMembers for crate::private_owners::PrivateOwners {
    /// The wait of a control request for the mob, with that request's
    /// bound (`HostedControlMobs::handler_for`): while the read of the mob
    /// is owed, which the host marks before it builds the mob (a call of
    /// the family can be the request that made the host load it), and then
    /// while a first read of the record is on its first attempt. It marks
    /// nothing at the bound, and a record that owes no read is not waited
    /// for.
    async fn owed_reads_awaited(&self, mob_id: &str) {
        self.read_of_the_mob_awaited(
            mob_id,
            crate::runtime::cross_mob_control::MEMBERS_APART_READ_WAIT,
        )
        .await;
    }

    /// A member the record names a person for; and a member the record
    /// cannot tell yet, which is kept on the closed side with them: its
    /// mob's durable records are not read (the read is owed, the mob was
    /// loaded a moment ago, or the mob was never loaded in this process).
    /// That is never so for a member of the launch's own mob, which is
    /// answered as before.
    fn is_private(&self, mob_id: &str, member: &str) -> bool {
        self.owner_of(mob_id, member).is_some()
            || matches!(
                self.person_for_a_reader(mob_id, member),
                crate::mob_announcements::MemberPerson::NotKnown
            )
    }
}

/// Whether a call of the family by `requester` judges by the mob's record
/// of the members private to a person, where `change` is the change the
/// call carries or plans (`None` for a withdrawal and a read). An agent's
/// call does: the record is asked of the asker
/// ([`IdentityGate::is_private`]) and of each agent the asker would be
/// shown ([`IdentityGate::sees`]). So does a change that names peers,
/// whoever asks: an agent private to a person is nobody's peer
/// ([`IdentityGate::peer_facts`]). No other call asks the record.
fn judges_by_private_members(
    requester: &ChangeRequester,
    change: Option<&IdentityChangeSpec>,
) -> bool {
    matches!(requester, ChangeRequester::Agent { .. })
        || change.is_some_and(|change| match change {
            IdentityChangeSpec::Create(create)
            | IdentityChangeSpec::CreateWithModels(super::CreateWithModels { create, .. }) => {
                create.agents.iter().any(|agent| !agent.peers.is_empty())
            }
            IdentityChangeSpec::Update(update) => !update.peers_add.is_empty(),
            IdentityChangeSpec::Archive(_)
            | IdentityChangeSpec::Unarchive(_)
            | IdentityChangeSpec::Remove(_)
            | IdentityChangeSpec::Adopt(_) => false,
        })
}

/// The family over the host's rules: see the module docs.
#[derive(Clone)]
pub(crate) struct IdentityGate {
    /// The launch's identity policy: `None` on a launch that gives none, or
    /// one whose `enabled` is false. Without it no change is made.
    policy: Option<Arc<IdentityCreationPolicy>>,
    /// The identity runtime, as a back-edge: the runtime holds the slot
    /// that holds this family, so the family never keeps it alive.
    identities: Weak<IdentityRuntime>,
    executor: Arc<LaunchExecutor>,
    hooks: Option<Arc<dyn IdentityHostHooks>>,
    private_members: Option<Arc<dyn PrivateMembers>>,
    /// The launch's explicit answers on agent memory, per profile: what
    /// the build customizer of the mob's agents is given. A memory enable
    /// is judged by them ([`Self::memory_bound`]).
    agent_memory_profiles: Arc<std::collections::BTreeMap<meerkat_mob::ProfileName, bool>>,
    /// Whether the mob's runtime is governed: its members admit only input
    /// their host's native authorization owner governs.
    governed_runtime: bool,
    /// Which agents the caller may see: every agent, unless the family is
    /// one caller's view of it ([`Self::seen_by`]).
    seen: Option<Arc<dyn PeerVisibility>>,
    /// The holder of the changes a person decides: on a launch that serves
    /// changes.
    decisions: Option<IdentityDecisions>,
    /// The driver that carries out the changes a person approved. It ends
    /// with the family: when the mob stops, or the runtime is dropped.
    _driver: Option<Arc<DecisionExecutorDriver>>,
    /// The runtime's decisions, to read the request a decision holds.
    decision_rows: Option<meerkat_runtime::decision::DurableDecisionService>,
    /// Whether a drive of the mob's owed seats is under way: one at a time.
    seat_drive: Arc<AtomicBool>,
    /// The launch's schedules, which follow an agent's archive, unarchive
    /// and removal: `None` on a launch that gives the family none.
    schedules: Option<Arc<dyn AgentSchedules>>,
    /// The mobs an agent's session owns, as the launch's agent mob tools
    /// record them: an archive and a removal of an agent that still owns
    /// one are refused when they are asked. `None` on a launch whose agents
    /// create no mobs.
    owned_mobs: Option<Arc<dyn OwnedMobs>>,
    /// The launch's gate on tool choices
    /// ([`meerkat_mob::IdentityToolChoiceGate`]): closed, unless the launch
    /// handed another in, as the gateway's does. While it is closed
    /// the family refuses a request
    /// that would give an agent a tool choice, change the one its record
    /// holds or take it back, and the read of an agent's tools says that
    /// no change is taken.
    tool_choice_gate: meerkat_mob::IdentityToolChoiceGate,
    /// The same profile store and model config as this mob's member builds.
    models: super::model_choice::MemberModels,
}

/// Ends a drive of the owed seats, however its task ends.
struct SeatDrive(Arc<AtomicBool>);

impl Drop for SeatDrive {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl std::fmt::Debug for IdentityGate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IdentityGate")
            .field(
                "policy_revision",
                &self.policy.as_deref().map(IdentityCreationPolicy::revision),
            )
            .field("host_hooks", &self.hooks.is_some())
            .finish_non_exhaustive()
    }
}

/// One agent as its record reads: what the family's changes are judged on
/// and what its reads answer. It is read the same way for every agent; the
/// record it comes from decides nothing here but whether a run-time change
/// may write it (`configured`).
#[derive(Debug, Clone)]
struct AgentFacts {
    /// Its name.
    name: String,
    /// Its spec, in the form its record holds.
    spec: CreatedIdentitySpec,
    /// The digest of that spec.
    spec_digest: Sha256Digest,
    /// Its spec revision, when its record counts one.
    revision: Option<u64>,
    /// Only a store-owned row records whether it still owes a build release.
    build_release_owed: Option<bool>,
    /// Whether its host's configuration declares it: a run-time change does
    /// not write a host's configuration.
    configured: bool,
    /// Where its member stands.
    readiness: AgentReadiness,
    /// Whether it is archived.
    archived: bool,
    /// How it came to exist, when its record says.
    provenance: Option<AgentProvenance>,
    /// The peers its changes listed.
    peers: Vec<String>,
    /// Whether the host's roster lists its name while it is served from its
    /// record: the roster's entry is not applied.
    roster_listing_superseded: bool,
    /// The operation it waits on its host for: the one that wrote its
    /// record first (its create), read from that record while Core holds
    /// the agent with no member for its host's preparation.
    awaited: Option<OperationId>,
}

impl AgentFacts {
    fn authority_labels(&self, policy: &IdentityCreationPolicy) -> BTreeMap<String, String> {
        self.spec
            .labels
            .iter()
            .filter(|(key, _)| policy.authority_field(key).is_some())
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }

    fn entry(&self, policy: &IdentityCreationPolicy) -> IdentityEntryFacts {
        IdentityEntryFacts::new(
            self.name.clone(),
            self.spec_digest.clone(),
            self.revision,
            self.spec.profile.as_str(),
            self.authority_labels(policy),
        )
        .with_labels(self.spec.labels.clone())
        .with_tool_overrides(row_tool_overrides(&self.spec))
    }

    fn peer(&self, policy: &IdentityCreationPolicy) -> PeerFacts {
        PeerFacts::new(
            Some(self.spec.profile.as_str().to_owned()),
            self.authority_labels(policy),
        )
    }

    fn summary(&self) -> AgentSummary {
        AgentSummary {
            name: self.name.clone(),
            display_name: self.spec.display_name.clone(),
            presentation_group: self.spec.presentation_group.clone(),
            profile: self.spec.profile.as_str().to_owned(),
            spec_digest: self.spec_digest.clone(),
            spec_revision: self.revision,
            archived: self.archived,
            readiness: self.readiness,
            provenance: self.provenance.clone(),
            open_operations: self.awaited.iter().cloned().collect(),
            // Said only when it is not the default, as a roster row's.
            addressability: match self.spec.addressability {
                meerkat_mob::IdentityAddressability::InternalOnly => {
                    Some(crate::identity_first::AgentAddressability::InternalOnly)
                }
                _ => None,
            },
            runtime_mode_override: self.spec.runtime_mode_override,
            roster_listing_superseded: self.roster_listing_superseded,
        }
    }

    fn record(&self) -> AgentRecord {
        AgentRecord {
            agent: self.summary(),
            instructions: self.spec.additional_instructions.clone(),
            context: self.spec.context.clone(),
            labels: self.spec.labels.clone(),
            peers: self.peers.clone(),
            tool_overrides: row_tool_overrides(&self.spec),
            build_release_owed: self.build_release_owed,
        }
    }
}

/// The digest of `spec`: the one spec digest every surface names. `None`
/// for a spec that has no canonical form.
fn digest_of(spec: &CreatedIdentitySpec) -> Option<Sha256Digest> {
    spec.spec_digest()
        .ok()
        .as_deref()
        .and_then(Sha256Digest::parse)
}

/// A read of the mob that failed: Core's typed refusal under its own kind,
/// and anything else as a mob that cannot be read now.
fn read_failed(error: MobError) -> IdentityRefusal {
    match refusal_of_error(error) {
        Ok(refusal) => refusal,
        Err(error) => IdentityRefusal::new(IdentityRefusalKind::MobNotRunning)
            .with_detail(format!("The mob's agents could not be read: {error}.")),
    }
}

/// Whether the record of the agent `name` holds tool overrides, as the
/// mob's identity store reads its row: the one place a set is stored. No
/// set for a name no row holds, for an agent its host configures, and for
/// a row with no record. A record this build cannot read may hold one, and
/// is answered as holding one. A surface that
/// refuses its caller every change of tools, and whose mob is served by a
/// family that is not the launch's own, asks it of an update that moves or
/// relabels an agent, since no family is told there to refuse the carried
/// set.
pub(crate) async fn agent_holds_tool_overrides(
    mob: &MobHandle,
    name: &str,
) -> Result<bool, IdentityRefusal> {
    let Some(member) = core_member_name(name) else {
        return Ok(false);
    };
    let IdentityEntryRead::Entry(view) = mob.identity_entry(&member).map_err(read_failed)? else {
        return Ok(false);
    };
    if view.origin != IdentityEntryOrigin::Created {
        return Ok(false);
    }
    Ok(
        match mob
            .identity_record(&view.identity)
            .await
            .map_err(read_failed)?
        {
            Some(CreatedIdentityObservation::Created(record)) => record
                .spec
                .as_ref()
                .is_some_and(|spec| !row_tool_overrides(spec).is_inherit()),
            Some(_) => true,
            None => false,
        },
    )
}

/// A commit that ended with no typed outcome: the change may or may not
/// have committed, and the same request asked again replays it or commits
/// it once.
fn unsettled(operation_id: &OperationId, error: &ExecutorError) -> IdentityRefusal {
    tracing::error!(
        operation_id = %operation_id,
        %error,
        "an identity change ended with no outcome; the same request asked again replays it or \
         commits it once"
    );
    IdentityRefusal::new(IdentityRefusalKind::AdmissionUnsettled {
        correlation: operation_id.as_str().to_owned(),
    })
    .with_detail(
        "The change did not finish: ask the same request again, with the same request_id. It \
         answers the change's result if it committed, and commits it once if it did not.",
    )
}

fn unknown_agent(field: &str) -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::IdentityUnknown).at(field)
}

/// The agent a request's tool overrides are fitted to
/// ([`ToolOverridesRequest::fit`]).
struct FittedAgent<'a> {
    /// The profile the agent is of once the request is carried out.
    profile: &'a str,
    /// Whether the launch's answer on agent memory for that profile is a
    /// bound.
    memory_bound: bool,
    /// The set the agent's record holds, where the request does not move
    /// the agent: a family written as the record holds it is no new write.
    /// `None` for a create and for an update that moves the agent.
    stored: Option<&'a super::tool_overrides::AgentToolOverrides>,
    /// The single tools the agent's record holds, whether or not the
    /// request moves the agent: an addition the record holds is carried by
    /// every save. `None` for a create.
    held_tools: Option<&'a BTreeSet<String>>,
    /// Whether the agent is placed on another host or bound to an external
    /// process.
    hosted: bool,
}

/// One agent's tool choice as a request would leave it, asked of the
/// caller's right ([`IdentityGate::admit_tool_choice`]).
pub(super) struct ToolChoiceChange<'a> {
    /// The agent's name.
    pub(super) name: &'a str,
    /// Its profile, as its record reads it (as a create makes it).
    pub(super) profile: &'a str,
    /// Every label its record carries.
    pub(super) labels: &'a BTreeMap<String, String>,
    /// The set its record holds; `None` for an agent a create makes.
    pub(super) before: Option<&'a AgentToolOverrides>,
    /// The set the request leaves it with.
    pub(super) after: &'a AgentToolOverrides,
    /// The single tools as the request wrote them, in its order: a refusal
    /// of one names it by its place there.
    pub(super) written: &'a [String],
    /// The request's member the set is written at.
    pub(super) field: &'a str,
}

/// What a caller that is shown every agent is told, in the detail of the
/// `identity_unknown` it is answered, when it reads the tools of an agent
/// or names its tool overrides and the agent's record is one this build
/// cannot read.
const RECORD_UNREADABLE_DETAIL: &str = "This agent's record exists but this build cannot read it: \
                                        its tools were not read and nothing was changed.";

/// Where the member of an entry stands, as a read names it.
fn readiness_of(mob: &MobHandle, view: &IdentityEntryView) -> AgentReadiness {
    if view.broken.is_some() {
        return AgentReadiness::Broken;
    }
    match &view.standing {
        EntryStanding::Seated(_) => {
            if mob.member_unmaterialized(&view.identity) {
                AgentReadiness::Dormant
            } else {
                AgentReadiness::Live
            }
        }
        EntryStanding::Retiring(_) => AgentReadiness::Retiring,
        EntryStanding::Unseated(UnseatedEntryCause::PreparationPending) => {
            AgentReadiness::PreparationPending
        }
        _ => AgentReadiness::Unseated,
    }
}

fn is_archived(view: &IdentityEntryView) -> bool {
    matches!(
        view.standing,
        EntryStanding::Unseated(UnseatedEntryCause::Archived)
    )
}

/// How a record says its agent came to exist.
fn provenance_of(record: &meerkat_mob::CreatedIdentityRecord) -> Option<AgentProvenance> {
    let provenance = &record.provenance;
    let entered = match provenance.entered {
        IdentityEntered::Created => AgentEntered::Created,
        IdentityEntered::Adopted { .. } => AgentEntered::Adopted,
        IdentityEntered::Imported => AgentEntered::Imported,
        _ => return None,
    };
    let (requester_kind, requester) = match &provenance.requester {
        IdentityChangeRequester::Agent { identity } => {
            (RequesterKind::Agent, identity_name_of_member(identity))
        }
        IdentityChangeRequester::Host { surface } => (RequesterKind::Host, surface.clone()),
        IdentityChangeRequester::Human { principal } => (RequesterKind::Human, principal.clone()),
        _ => return None,
    };
    let consent = match &provenance.consent {
        IdentityChangeConsent::Policy {
            outcome: IdentityPolicyOutcome::Notify,
        } => ConsentSummary::Notified,
        IdentityChangeConsent::Policy { .. } => ConsentSummary::Allowed,
        IdentityChangeConsent::Decided { .. } => ConsentSummary::Decided,
        IdentityChangeConsent::Imported { .. } => ConsentSummary::Imported,
        _ => return None,
    };
    Some(AgentProvenance {
        entered,
        requester_kind,
        requester,
        at_ms: provenance.at_ms,
        consent,
    })
}

/// The change kind Core's receipt names for the change `change`.
fn receipt_kind(change: &IdentityChangeSpec) -> IdentityChangeKind {
    match change {
        IdentityChangeSpec::Create(_) | IdentityChangeSpec::CreateWithModels(_) => {
            IdentityChangeKind::Create
        }
        IdentityChangeSpec::Update(_) => IdentityChangeKind::Update,
        IdentityChangeSpec::Archive(_) => IdentityChangeKind::Archive,
        IdentityChangeSpec::Unarchive(_) => IdentityChangeKind::Unarchive,
        IdentityChangeSpec::Remove(_) => IdentityChangeKind::Remove,
        IdentityChangeSpec::Adopt(_) => IdentityChangeKind::Adopt,
    }
}

/// The agents the change `change` names, in name order.
fn named_agents(change: &IdentityChangeSpec) -> BTreeSet<String> {
    match change {
        IdentityChangeSpec::Create(create)
        | IdentityChangeSpec::CreateWithModels(super::CreateWithModels { create, .. }) => create
            .agents
            .iter()
            .map(|agent| agent.name.clone())
            .collect(),
        IdentityChangeSpec::Update(update) => BTreeSet::from([update.name.clone()]),
        IdentityChangeSpec::Archive(agent)
        | IdentityChangeSpec::Unarchive(agent)
        | IdentityChangeSpec::Remove(agent)
        | IdentityChangeSpec::Adopt(agent) => BTreeSet::from([agent.name.clone()]),
    }
}

/// A normalized request with what the gate read to make it.
struct Judged {
    normalized: NormalizedChange,
    /// Whether the agent the request changes is one its host configures.
    configured_target: bool,
    /// Whether the host's roster lists the agent the request changes while
    /// it is served from its record.
    roster_listing_superseded: bool,
}

impl Judged {
    /// The normalized change of the one agent `target`.
    fn of(normalized: impl Into<NormalizedChange>, target: &AgentFacts) -> Self {
        Self {
            normalized: normalized.into(),
            configured_target: target.configured,
            roster_listing_superseded: target.roster_listing_superseded,
        }
    }
}

/// The refusal of a change of tools that would be held for a person's
/// decision, asked on a surface that says `tools_by_surface` of it. Where
/// the surface judges it by its caller's right on the agent
/// ([`ToolsBySurface::ByRight`]): `approval_unavailable`, at the member
/// the right was asked at. The right is asked when the change is
/// requested, of the caller's own view. A held change is carried out
/// later, by the host, when nothing can ask that caller's right again, so
/// a right lost in between would still write. Such a change is therefore
/// not held: where the rules allow it at once it is made under the right
/// just asked, and where they would hold it, it is refused here, before
/// anything is held or written. `None` for every other call: one whose
/// surface judges no right (the host's own surfaces, an administrator of
/// a Console), one the rules allow at once, and a request that asked no
/// right on an agent's tools.
///
/// An interim limit of the path a person who is no administrator takes,
/// not the end of held changes of tools: holding one soundly needs the
/// caller's right to be asked again when it is carried out.
pub(super) fn not_held_under_a_right(
    tools_by_surface: ToolsBySurface,
    normalized: &NormalizedChange,
) -> Option<IdentityRefusal> {
    if tools_by_surface != ToolsBySurface::ByRight
        || consent_of_outcome(normalized.outcome()).is_some()
    {
        return None;
    }
    let field = normalized.tools_right_at()?;
    Some(
        IdentityRefusal::new(IdentityRefusalKind::ApprovalUnavailable)
            .at(field)
            .with_detail(
                "The host's rules hold this change for a person's decision, and a change of an \
                 agent's tools asked under your own right on the agent is not held: nothing was \
                 written. An administrator can ask it.",
            ),
    )
}

/// The change class a refusal of `change` names before any rule is read.
fn class_of(change: &IdentityChangeSpec) -> ChangeClass {
    match change {
        IdentityChangeSpec::Create(_) | IdentityChangeSpec::CreateWithModels(_) => {
            ChangeClass::Create
        }
        IdentityChangeSpec::Update(update) if update.set.profile.is_some() => ChangeClass::Profile,
        IdentityChangeSpec::Update(update)
            if update.set.model.is_some() || update.set.clear_model =>
        {
            ChangeClass::Capability
        }
        IdentityChangeSpec::Update(update)
            if !update.peers_add.is_empty() || !update.peers_remove.is_empty() =>
        {
            ChangeClass::Peers
        }
        IdentityChangeSpec::Update(_) => ChangeClass::Descriptive,
        IdentityChangeSpec::Archive(_) | IdentityChangeSpec::Unarchive(_) => ChangeClass::Archive,
        IdentityChangeSpec::Remove(_) => ChangeClass::Remove,
        IdentityChangeSpec::Adopt(_) => ChangeClass::Adopt,
    }
}

/// Whether the update `update` names tool overrides and nothing else: a
/// change of an agent's tools alone, which no change class names.
fn names_tools_alone(update: &UpdateAgent) -> bool {
    let set = &update.set;
    set.tool_overrides.is_some() && set.instructions.is_none() && names_no_other_fields(update)
}

impl InstructionEditor {
    /// Only the selected transport may capture this one instruction update.
    /// The native reservation then checks the exact section and target.
    fn permits(
        self,
        speaker: &meerkat_core::PrincipalRef,
        requester: &ChangeRequester,
        call: &IdentityChangeCall,
    ) -> bool {
        let IdentityChangeSpec::Update(update) = &call.change else {
            return false;
        };
        if speaker.kind != meerkat_core::PrincipalKind::Human
            || speaker.validate_qualified().is_err()
        {
            return false;
        }
        let authorized = match (self, requester) {
            (Self::ConsoleAuthor, ChangeRequester::Human { principal }) => {
                DecisionPrincipalKey::of(speaker).is_ok_and(|key| key.as_str() == principal)
            }
            (
                Self::StdioOperator,
                ChangeRequester::Host {
                    surface,
                    operator: true,
                },
            ) => surface == crate::rpc::HOST_RPC_SURFACE,
            _ => false,
        };
        authorized
            && call.operation_id.is_of(&requester.recorded())
            && update.proposer.is_none()
            && update.source_evidence.is_none()
            && matches!(update.set.instructions.as_deref(), Some([_]))
            && update.set.tool_overrides.is_none()
            && names_no_other_fields(update)
    }
}

/// No changes besides instructions or tools, checked by the caller.
fn names_no_other_fields(update: &UpdateAgent) -> bool {
    let set = &update.set;
    set.display_name.is_none()
        && set.presentation_group.is_none()
        && !set.clear_presentation_group
        && set.context.is_none()
        && set.labels.is_none()
        && set.labels_remove.is_empty()
        && set.profile.is_none()
        && set.model.is_none()
        && !set.clear_model
        && set.addressability.is_none()
        && set.runtime_mode_override.is_none()
        && update.peers_add.is_empty()
        && update.peers_remove.is_empty()
}

/// The refusal of `change`, or of its plan, on a launch that gives no
/// identity creation policy (or one whose `enabled` is false): the change
/// is denied, under its change class, or as a change of tools where it
/// changes an agent's tools alone.
fn no_policy_for(change: &IdentityChangeSpec) -> IdentityRefusal {
    match change {
        IdentityChangeSpec::Update(update) if names_tools_alone(update) => {
            no_policy(IdentityRefusalKind::ToolsChangeDenied)
        }
        change => no_policy(IdentityRefusalKind::ChangeDenied {
            change: class_of(change),
        }),
    }
}

/// The refusal `kind` of a change, or of its plan, on a launch that gives
/// no identity creation policy (or one whose `enabled` is false).
fn no_policy(kind: IdentityRefusalKind) -> IdentityRefusal {
    IdentityRefusal::new(kind).with_detail(
        "This launch gives no identity creation policy, so no agent is created or changed at \
         run time: nothing was changed. Its agents are still read.",
    )
}

/// Why the rules refuse the create a directory asks them about, as a
/// profile's entry says it: the default outcome denied it, because no rule
/// governs it; a rule denied it; or the outcome that answers it, a rule's
/// or the default's, needs a person and nobody can be named. A refusal of
/// another kind has no cause a directory names.
fn directory_cause(refused: &PlanRefused) -> Option<DirectoryCause> {
    match &refused.refusal.kind {
        IdentityRefusalKind::ChangeDenied { .. } if refused.denied_by_default => {
            Some(DirectoryCause::NoRule)
        }
        IdentityRefusalKind::ChangeDenied { .. } => Some(DirectoryCause::RuleDenies),
        IdentityRefusalKind::ApprovalUnavailable => Some(DirectoryCause::ApprovalUnavailable),
        _ => None,
    }
}

/// How generous a directory verdict is to its caller: allowed above a
/// decision, a decision above a refusal.
fn generosity(verdict: &DirectoryVerdict) -> u8 {
    match verdict {
        DirectoryVerdict::Allowed => 2,
        DirectoryVerdict::NeedsDecision { .. } => 1,
        DirectoryVerdict::NotAllowed { .. } => 0,
    }
}

/// An entry of the mob whose record this build cannot read is left out of
/// a page, and said once per read in the log: it is no agent this family
/// can show or change.
fn unreadable(view: &IdentityEntryView) {
    tracing::warn!(
        identity = %identity_name_of_member(&view.identity),
        "an agent's record cannot be read by this build: it is left out of the page"
    );
}

/// Whether a directory entry of `name` and `display_name` is one `query`
/// selects: every entry without a query, else one whose name or display
/// name contains it, whatever the case.
fn query_selects(query: Option<&str>, name: &str, display_name: Option<&str>) -> bool {
    query.is_none_or(|query| {
        name.to_lowercase().contains(query)
            || display_name.is_some_and(|display| display.to_lowercase().contains(query))
    })
}

impl IdentityGate {
    /// The family over `policy`, for the agents `identities` serves,
    /// committing through `executor`. Without a policy it serves the reads
    /// and refuses every change.
    fn new(
        policy: Option<Arc<IdentityCreationPolicy>>,
        identities: &Arc<IdentityRuntime>,
        executor: Arc<LaunchExecutor>,
    ) -> Self {
        Self {
            policy,
            identities: Arc::downgrade(identities),
            executor,
            hooks: None,
            private_members: None,
            agent_memory_profiles: Arc::default(),
            governed_runtime: false,
            seen: None,
            decisions: None,
            _driver: None,
            decision_rows: None,
            seat_drive: Arc::new(AtomicBool::new(false)),
            schedules: None,
            owned_mobs: None,
            tool_choice_gate: meerkat_mob::IdentityToolChoiceGate::closed(),
            models: super::model_choice::MemberModels::default(),
        }
    }

    /// This family, under the launch's gate on tool choices `gate`
    /// ([`IdentityFamilyOptions::tool_choice_gate`]).
    #[must_use]
    pub(crate) fn with_tool_choice_gate(
        mut self,
        gate: meerkat_mob::IdentityToolChoiceGate,
    ) -> Self {
        self.tool_choice_gate = gate;
        self
    }

    /// The refusal of a request for the tool choice it names, while the
    /// gate on tool choices is closed: `unsupported`
    /// ([`TOOL_CHOICES_NOT_TAKEN`]) at `field`.
    fn tool_choices_not_taken(field: impl Into<String>) -> IdentityRefusal {
        IdentityRefusal::new(IdentityRefusalKind::Unsupported {
            feature: TOOL_CHOICES_NOT_TAKEN.to_owned(),
        })
        .at(field)
    }

    /// Admit the tool choice `change` leaves one agent with, asked by the
    /// caller `facts` describe, under the launch's gate on tool choices
    /// `launch`. A change that leaves the agent's choice as
    /// its record holds it (none, for an agent a create makes) asks
    /// nothing. Otherwise, in this order:
    ///
    /// - while the launch's gate on tool choices is closed: `unsupported`
    ///   ([`TOOL_CHOICES_NOT_TAKEN`]) at the member;
    /// - a caller whose surface judges none of its changes of tools (the
    ///   host's own caller, an administrator of the Console's access
    ///   configuration) holds whatever the host makes available: admitted,
    ///   a whole family's enable included;
    /// - a caller whose surface judges by its right
    ///   ([`ToolsBySurface::ByRight`]) adds single tools alone: a set that
    ///   changes the record's families is the surface's own refusal, at
    ///   the first such family; each tool the set adds to the record must
    ///   be one a rule of the caller lists
    ///   ([`PeerVisibility::may_assign_tool`]), else `unsupported`
    ///   ([`TOOL_GRANT_REQUIRED`]) at that tool's place in the request; a
    ///   tool the set hands back asks no unit (the caller's right on the
    ///   agent was asked before this);
    /// - any other caller is the surface's own refusal, at the member.
    ///
    /// Core's writers stand behind it: the executor hands each write to
    /// Core under a gate no wider than the write needs.
    pub(super) fn admit_tool_choice(
        launch: meerkat_mob::IdentityToolChoiceGate,
        facts: &RequesterFacts,
        change: &ToolChoiceChange<'_>,
    ) -> Result<(), IdentityRefusal> {
        let unchanged = change.before.map_or_else(
            || change.after.is_inherit(),
            |before| before == change.after,
        );
        if unchanged {
            return Ok(());
        }
        if launch.is_closed() {
            return Err(Self::tool_choices_not_taken(change.field));
        }
        let denied =
            |at: String| IdentityRefusal::new(IdentityRefusalKind::ToolsChangeDenied).at(at);
        let view = match (facts.tools_by_surface, &facts.tools_view) {
            (ToolsBySurface::Left, _) => return Ok(()),
            (ToolsBySurface::ByRight, Some(ToolsView(view))) => view,
            (ToolsBySurface::ByRight, None) | (ToolsBySurface::Refused, _) => {
                return Err(denied(change.field.to_owned()).refused_by_the_surface());
            }
        };
        let none = BTreeMap::new();
        let held = change.before.map_or(&none, AgentToolOverrides::families);
        let left = change.after.families();
        if let Some(family) = ToolFamily::ALL
            .into_iter()
            .find(|family| held.get(family) != left.get(family))
        {
            // The one entry of the choice the caller is refused: the
            // surface's answer names it.
            return Err(
                denied(format!("{}.families.{}", change.field, family.token()))
                    .refused_by_the_surface_at_its_entry(),
            );
        }
        for (place, tool) in change.after.tools().iter().enumerate() {
            if change
                .before
                .is_some_and(|before| before.tools().contains(tool))
            {
                continue;
            }
            if !view.may_assign_tool(change.name, change.profile, change.labels, tool) {
                let index = change
                    .written
                    .iter()
                    .position(|written| written == tool)
                    .unwrap_or(place);
                return Err(IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                    feature: TOOL_GRANT_REQUIRED.to_owned(),
                })
                .at(format!("{}.tools[{index}]", change.field)));
            }
        }
        Ok(())
    }

    /// [`Self::admit_tool_choice`] for each of the `agents` of the create
    /// `request` was normalized from, at that agent's `tool_overrides`, by
    /// its place in the request. `written` holds, for each agent, the
    /// single tools as the request wrote them. Asked once the request's own
    /// refusals and the host's rules have had their say, so nothing is held
    /// for a decision, and nothing committed, for a choice no record takes.
    fn admit_created_tool_choices(
        &self,
        facts: &RequesterFacts,
        agents: &[super::family::AgentSpec],
        written: &[Vec<String>],
        request: &IdentityRequest,
    ) -> Result<(), IdentityRefusal> {
        let RequestAction::Create { identities } = &request.action else {
            return Ok(());
        };
        for (index, agent) in agents.iter().enumerate() {
            let Some(created) = identities
                .iter()
                .find(|created| created.spec.identity.as_str() == agent.name)
            else {
                continue;
            };
            Self::admit_tool_choice(
                self.tool_choice_gate,
                facts,
                &ToolChoiceChange {
                    name: &agent.name,
                    profile: created.spec.profile.as_str(),
                    labels: &created.spec.labels,
                    before: None,
                    after: &created.tool_overrides,
                    written: written.get(index).map_or(&[], Vec::as_slice),
                    field: &format!("agents[{index}].tool_overrides"),
                },
            )?;
        }
        Ok(())
    }

    /// [`Self::admit_tool_choice`] for the update `request` was normalized
    /// from, where it names a set of tool overrides that is not the one
    /// the agent's record `row` holds: at `set.tool_overrides`. An update
    /// that names no set, and one that names the set the record holds,
    /// asks nothing.
    fn admit_changed_tool_choice(
        &self,
        facts: &RequesterFacts,
        row: &meerkat_mob::CreatedIdentitySpec,
        written: &[String],
        request: &IdentityRequest,
    ) -> Result<(), IdentityRefusal> {
        let RequestAction::Update(updated) = &request.action else {
            return Ok(());
        };
        let Some(after) = updated.tool_overrides.as_ref() else {
            return Ok(());
        };
        let before = row_tool_overrides(row);
        Self::admit_tool_choice(
            self.tool_choice_gate,
            facts,
            &ToolChoiceChange {
                name: row.identity.as_str(),
                profile: row.profile.as_str(),
                labels: &row.labels,
                before: Some(&before),
                after,
                written,
                field: "set.tool_overrides",
            },
        )
    }

    /// This family, asking `owned` which mobs an agent's session owns: an
    /// archive and a removal of an agent that still owns one are refused
    /// when they are asked ([`Self::refuse_while_owning_mobs`]).
    #[must_use]
    pub(crate) fn with_owned_mobs(mut self, owned: Arc<dyn OwnedMobs>) -> Self {
        self.owned_mobs = Some(owned);
        self
    }

    /// An archive and a removal of an agent whose session still owns mobs
    /// are refused `owns_mobs` when they are asked: both retire the agent's
    /// member, and those mobs end with the session's archive. The request
    /// was normalized first, so what its rules deny, and a spec that moved,
    /// are refused as such; this refusal then comes before anything is
    /// held, so nobody is asked to decide a change that could only be
    /// refused, and a plan of the change answers it too. The seam refuses
    /// the same change again when it is carried out.
    ///
    /// The grant is judged first, as the seam judges it: an agent whose
    /// grant does not admit the change is not answered here. It goes on as
    /// it did before this check existed, is answered by its grant where
    /// the change is carried out, and is told nothing of the mobs.
    ///
    /// Where the launch cannot say which mobs it hosts, the change is
    /// refused retryable, in one sentence that is the same for every
    /// caller ([`owned_mobs_unread`]).
    async fn refuse_while_owning_mobs(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        operation_id: &OperationId,
        request: &IdentityRequest,
    ) -> Result<(), IdentityRefusal> {
        let Some(owned) = &self.owned_mobs else {
            return Ok(());
        };
        let (RequestAction::Archive { identity, .. } | RequestAction::Remove { identity, .. }) =
            &request.action
        else {
            return Ok(());
        };
        let Some(member) = core_member_name(identity) else {
            return Ok(());
        };
        // A grant that refuses, and one that cannot be asked now, both leave
        // the answer to the seam, which asks it again before anything else.
        if !matches!(
            whole_change_grant_refusal(mob, operation_id, requester, request, &member).await,
            Ok(None)
        ) {
            return Ok(());
        }
        match refused_while_owning_mobs(owned.as_ref(), mob, requester, &member).await {
            Ok(None) => Ok(()),
            Ok(Some(refusal)) => Err(refusal),
            Err(error) => Err(owned_mobs_unread(&error)),
        }
    }

    /// This family, with the launch's schedules `schedules`: a plan says
    /// which of them a change would take with it, and a change asked again
    /// has them follow it again.
    #[must_use]
    pub(crate) fn with_schedules(mut self, schedules: Arc<dyn AgentSchedules>) -> Self {
        self.schedules = Some(schedules);
        self
    }

    /// Have the schedules that target the agent of `change` follow it
    /// again, when `change` is asked again after it committed: a caller
    /// that got no answer asks again, and the schedules converge. They
    /// follow only a change the agent still stands by: an archive while the
    /// agent is archived, an unarchive while it is not, a removal once the
    /// agent is gone. So a request that is asked again after a later change
    /// undid it moves no schedule.
    async fn follow_schedules_again(
        &self,
        mob: &MobHandle,
        change: &IdentityChangeSpec,
        requester: &ChangeRequester,
        outcome: IdentityOutcome,
    ) -> IdentityOutcome {
        let Some(schedules) = &self.schedules else {
            return outcome;
        };
        let (effect, name) = match change {
            IdentityChangeSpec::Archive(agent) => (ScheduleEffect::Paused, &agent.name),
            IdentityChangeSpec::Unarchive(agent) => (ScheduleEffect::Resumed, &agent.name),
            IdentityChangeSpec::Remove(agent) => (ScheduleEffect::Ended, &agent.name),
            _ => return outcome,
        };
        // A superseded change has nothing to follow. Failure to read
        // the agent leaves the work outstanding and must remain visible
        // on every retry, even though the identity change is committed.
        let followed = match self.agent(mob, name).await {
            Err(_) => SchedulesFollowed::new(effect, Vec::new(), true),
            Ok(current) => {
                let stands = match (effect, current) {
                    (ScheduleEffect::Paused, Some(agent)) => agent.archived,
                    (ScheduleEffect::Resumed, Some(agent)) => !agent.archived,
                    (ScheduleEffect::Ended, None) => true,
                    _ => false,
                };
                if !stands {
                    return outcome;
                }
                schedules.follow(mob.mob_id().as_str(), name, effect).await
            }
        };
        outcome.with_schedules(name, schedules_shown_to(&requester.recorded(), followed))
    }

    /// Drive the mob's owed seats again, beside the change that came by. An
    /// agent whose first message did not start is owed its seat; the mob
    /// seats it at its next start, and every change has it seated now, so
    /// no agent waits for a restart. The change does not wait for the
    /// drive: a seat can take as long as an agent's start, and a change's
    /// answer never waits on another agent's start. One drive runs at a
    /// time. With none owed it reads the mob's published state and does
    /// nothing.
    fn drive_owed_seats(&self, mob: &MobHandle) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.seat_drive.swap(true, Ordering::AcqRel) {
            return;
        }
        let drive = SeatDrive(Arc::clone(&self.seat_drive));
        let mob = mob.clone();
        runtime.spawn(async move {
            let _drive = drive;
            let still_owed = mob.seat_owed_store_owned_identities().await;
            if !still_owed.is_empty() {
                tracing::warn!(
                    owed = still_owed.len(),
                    "agents are still owed their seat after the seats were driven again"
                );
            }
        });
    }

    /// This family, holding the changes a person decides in `decisions`,
    /// which `driver` carries out.
    #[must_use]
    pub(crate) fn with_decisions(
        mut self,
        decisions: IdentityDecisions,
        driver: Option<DecisionExecutorDriver>,
        rows: meerkat_runtime::decision::DurableDecisionService,
    ) -> Self {
        self.decisions = Some(decisions);
        self._driver = driver.map(Arc::new);
        self.decision_rows = Some(rows);
        self
    }

    /// The request the decision `decision_id` holds while it waits. A body
    /// that cannot be read here is `operation_reused`: nothing is taken for
    /// a held request that cannot be read.
    fn held_request(&self, decision_id: &str) -> Result<IdentityRequest, IdentityRefusal> {
        let reused = || IdentityRefusal::new(IdentityRefusalKind::OperationReused);
        let rows = self.decision_rows.as_ref().ok_or_else(reused)?;
        let id =
            meerkat_core::approval::decision::DecisionId::new(decision_id).map_err(|_| reused())?;
        let row = rows.get(&id).map_err(|_| reused())?;
        HeldIdentityChange::of(&row)
            .map(|held| held.request)
            .map_err(|_| reused())
    }

    /// Whether `request` is the request the decision behind `state` holds.
    /// A decision that still waits is compared by its request's digest; one
    /// that ended is the answer of its operation for good, whatever is
    /// asked under it.
    fn same_as_held(
        &self,
        state: &IdentityOutcome,
        request: &IdentityRequest,
    ) -> Result<(), IdentityRefusal> {
        let IdentityOutcome::PendingDecision { decision_id, .. } = state else {
            return Ok(());
        };
        let held = self.held_request(decision_id)?;
        match (request.request_digest(), held.request_digest()) {
            (Ok(asked), Ok(holds)) if asked == holds => Ok(()),
            _ => Err(IdentityRefusal::new(IdentityRefusalKind::OperationReused)),
        }
    }

    /// Whether the call `change` asks the change the decision behind
    /// `state` holds, as far as a call can be told without judging it: its
    /// change kind and the agents it names, as the replay of a committed
    /// change is compared with its receipt. A decision that ended is the
    /// answer of its operation for good, whatever is asked under it.
    fn names_the_held_change(&self, state: &IdentityOutcome, call: &IdentityChangeCall) -> bool {
        let change = &call.change;
        let IdentityOutcome::PendingDecision { decision_id, .. } = state else {
            return true;
        };
        let Ok(held) = self.held_request(decision_id) else {
            return false;
        };
        let same_kind = matches!(
            (change, &held.action),
            (
                IdentityChangeSpec::Create(_) | IdentityChangeSpec::CreateWithModels(_),
                RequestAction::Create { .. }
            ) | (IdentityChangeSpec::Update(_), RequestAction::Update(_))
                | (
                    IdentityChangeSpec::Archive(_),
                    RequestAction::Archive { .. }
                )
                | (
                    IdentityChangeSpec::Unarchive(_),
                    RequestAction::Unarchive { .. }
                )
                | (IdentityChangeSpec::Remove(_), RequestAction::Remove { .. })
                | (IdentityChangeSpec::Adopt(_), RequestAction::Adopt { .. })
        );
        let held_agents: BTreeSet<String> = held
            .action
            .identities()
            .into_iter()
            .map(str::to_owned)
            .collect();
        if !same_kind || named_agents(change) != held_agents {
            return false;
        }
        // Normalization failed. Comparing only the sets above would forgive
        // duplicate names, including a repeat of one selected identity in
        // place of a different identity's selection.
        if let Some(create) = change.create_agents()
            && create.agents.len() != held_agents.len()
        {
            return false;
        }
        match change {
            IdentityChangeSpec::Update(update) => {
                let RequestAction::Update(saved) = &held.action else {
                    return false;
                };
                super::AgentModelChange::requested(
                    update.set.model.as_ref(),
                    update.set.clear_model,
                )
                .is_ok_and(|model| model == saved.model)
            }
            IdentityChangeSpec::Create(_) => held.selected_models().next().is_none(),
            IdentityChangeSpec::CreateWithModels(request) => {
                let selected: BTreeMap<_, _> = held.selected_models().collect();
                request
                    .agents()
                    .all(|(agent, choice)| selected.get(agent.name.as_str()).copied() == choice)
            }
            _ => true,
        }
    }

    /// Whether the call `change`, of the held request's change kind and
    /// agents, names tool overrides other than the ones the request the
    /// decision behind `state` holds: an update that names a set other
    /// than the one the held update writes, or a create that names for an
    /// agent a set other than the one the held create gives it. Such a
    /// call is not the held request asked again, and is answered for
    /// itself. A call that names no tool overrides is told from the held
    /// request by its change kind and agents alone; so is every call under
    /// a decision that ended, and one whose held request cannot be read.
    ///
    /// The sets are compared in the form a record holds them. A named set
    /// that cannot be put in that form (one an agent names, one with a
    /// family no agent has or a word no switch is) is another set
    /// whatever the held request holds: a request that named such a set
    /// was refused and never held.
    ///
    /// The comparison is with what the held request stores, not with what
    /// it wrote, so the held request asked again reads as another set in
    /// two cases, and is then answered for itself, never taken for
    /// another's: where it names a switch that only restates the agent's
    /// profile, which is not stored; and where it names a set equal to
    /// the one the agent's record holds (an empty set on an agent with
    /// none included), which the held update does not write. Both fail
    /// closed: the call is answered the judgment's refusal, and nothing
    /// is held, written or carried out by it.
    fn names_other_tool_overrides(
        &self,
        state: &IdentityOutcome,
        change: &IdentityChangeSpec,
    ) -> bool {
        let IdentityOutcome::PendingDecision { decision_id, .. } = state else {
            return false;
        };
        let Ok(held) = self.held_request(decision_id) else {
            return false;
        };
        let requester = &held.requester;
        let other = |named: Option<&ToolOverridesRequest>,
                     held_set: Option<&AgentToolOverrides>| {
            named.is_some_and(
                |named| match named.normalized(requester, "tool_overrides") {
                    Ok(set) => Some(&set) != held_set,
                    Err(_) => true,
                },
            )
        };
        match (change, &held.action) {
            (IdentityChangeSpec::Update(update), RequestAction::Update(updated)) => other(
                update.set.tool_overrides.as_ref(),
                updated.tool_overrides.as_ref(),
            ),
            (
                IdentityChangeSpec::Create(create)
                | IdentityChangeSpec::CreateWithModels(super::CreateWithModels { create, .. }),
                RequestAction::Create { identities },
            ) => create.agents.iter().any(|agent| {
                let held_set = identities
                    .iter()
                    .find(|created| created.spec.identity.as_str() == agent.name)
                    .map(|created| &created.tool_overrides);
                other(agent.tool_overrides.as_ref(), held_set)
            }),
            _ => false,
        }
    }

    /// This family as a caller that sees the agents `seen` admits calls it.
    #[must_use]
    pub(crate) fn seen_by(&self, seen: Arc<dyn PeerVisibility>) -> Self {
        Self {
            seen: Some(seen),
            ..self.clone()
        }
    }

    /// Whether `requester` is shown every agent of the mob: the host, and
    /// a caller whose view says so. An agent never is (an agent private
    /// to a person is hidden from it), and neither is a caller with any
    /// other view.
    fn shown_every_agent(&self, requester: &ChangeRequester) -> bool {
        !matches!(requester, ChangeRequester::Agent { .. })
            && self
                .seen
                .as_ref()
                .is_none_or(|seen| seen.sees_every_agent())
    }

    /// `outcome` as `requester` reads it. A taken name cannot be created,
    /// whoever asks, so a refused create always says that much; what holds
    /// the name (an agent, a removed agent's name, a worker member) is
    /// told only to a requester that is shown every agent. To any other
    /// the holder reads `identity` whatever it is, so the refusal of a
    /// name an agent it is not shown holds is the refusal of any taken
    /// name.
    fn shown_outcome(
        &self,
        requester: &ChangeRequester,
        outcome: IdentityOutcome,
    ) -> IdentityOutcome {
        match outcome {
            IdentityOutcome::Refused(refusal) => {
                IdentityOutcome::Refused(self.shown_refusal(requester, refusal))
            }
            outcome => outcome,
        }
    }

    /// `refusal` as `requester` reads it: the rule of
    /// [`Self::shown_outcome`], for a refusal that is no outcome of a
    /// change (a plan's).
    fn shown_refusal(
        &self,
        requester: &ChangeRequester,
        mut refusal: IdentityRefusal,
    ) -> IdentityRefusal {
        if !self.shown_every_agent(requester)
            && let IdentityRefusalKind::NameTaken { by } = &mut refusal.kind
        {
            *by = super::NameTakenBy::Identity;
        }
        refusal
    }

    /// The refusal of a create under a taken name, said before the create
    /// is held for a person, and by the plan of a create that would be
    /// held: `name_taken` at the agent of the request that asked for the
    /// name. Core decides every name when a change commits and refuses a
    /// taken one there; this says the same sooner, and only where it tells
    /// `requester` nothing it is not shown already. The caller's view shows
    /// the name, and either an agent holds it that `requester` is shown, or
    /// a removed agent's name, a worker member or a record this build
    /// cannot read holds it and the call has no view and is no agent's (a
    /// call the host makes itself, for itself or for a person, which is
    /// shown everything). A view decides agents, by their
    /// records: of what else holds a name it knows nothing to decide by,
    /// so a caller that has one is told of none of it here, whatever the
    /// view says of every agent. Every other taken name is left to the
    /// commit, and so is a name taken after this read: such a create is
    /// held and planned as a create under a name no agent holds. What
    /// holds a name is read from the state the mob last published, which
    /// the commit decides on, and nothing is written.
    async fn refuse_shown_taken_names(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        change: &IdentityChangeSpec,
    ) -> Result<(), IdentityRefusal> {
        let Some(create) = change.create_agents() else {
            return Ok(());
        };
        let shown_everything = self.is_shown_every_agent(requester);
        for (index, agent) in create.agents.iter().enumerate() {
            let name = agent.name.as_str();
            let Some(member) = core_member_name(name) else {
                continue;
            };
            if !self.view_shows(name) {
                continue;
            }
            // A name whose entry cannot be read is the commit's to decide,
            // as it was.
            let Ok(holder) = mob.identity_entry(&member) else {
                continue;
            };
            let by = match holder {
                IdentityEntryRead::Entry(_) => {
                    if !self.sees_named(mob, requester, name).await {
                        continue;
                    }
                    super::NameTakenBy::Identity
                }
                held => {
                    if !shown_everything {
                        continue;
                    }
                    match held {
                        IdentityEntryRead::NotAnEntry { worker: Some(_) } => {
                            super::NameTakenBy::Worker
                        }
                        IdentityEntryRead::Unreadable { .. } => super::NameTakenBy::Unreadable,
                        IdentityEntryRead::Removed => super::NameTakenBy::Removed,
                        _ => continue,
                    }
                }
            };
            return Err(IdentityRefusal::new(IdentityRefusalKind::NameTaken { by })
                .at(format!("agents[{index}].name")));
        }
        Ok(())
    }

    /// Whether the caller's view of the mob shows the agent `name`: every
    /// agent, for a call that has no view. It is asked by name and first,
    /// so nothing is read of an agent the view hides.
    fn view_shows(&self, name: &str) -> bool {
        self.seen.as_ref().is_none_or(|seen| seen.sees(name))
    }

    /// Whether the caller's view of the mob shows `agent` as its own record
    /// reads it: its name, its profile and its labels. Every agent, for a
    /// call that has no view. What a view decides of an agent's profile or
    /// labels it decides here, on the record, so an agent no member is
    /// seated for (an archived one, one owed its seat) is decided as a
    /// seated one is.
    fn view_shows_record(&self, agent: &AgentFacts) -> bool {
        self.seen.as_ref().is_none_or(|seen| {
            seen.sees_record(&agent.name, agent.spec.profile.as_str(), &agent.spec.labels)
        })
    }

    /// Whether the caller's view of the mob lets it change the tools of
    /// `agent` as its own record reads it: its name, its profile and its
    /// labels. Every agent's, for a call that has no view. The read of an
    /// agent's tools says it; a change is asked it where it is normalized
    /// (`tools_change_right`), of the agent as it leaves the change too.
    fn view_lets_change_tools(&self, agent: &AgentFacts) -> bool {
        self.seen.as_ref().is_none_or(|seen| {
            seen.may_change_tools(&agent.name, agent.spec.profile.as_str(), &agent.spec.labels)
        })
    }

    /// Whether `requester` is shown `agent`: the one rule every read of the
    /// family goes through, and every target of a change. A caller is shown
    /// the agents its view of the mob shows it, by name and as their own
    /// records read, and an agent is shown no agent that is private to a
    /// person, whatever view its call has.
    fn sees(&self, mob: &MobHandle, requester: &ChangeRequester, agent: &AgentFacts) -> bool {
        self.view_shows(&agent.name)
            && self.view_shows_record(agent)
            && !(matches!(requester, ChangeRequester::Agent { .. })
                && self.is_private_agent(mob, agent))
    }

    /// Whether `agent` is private to a person. Its own record says so: the
    /// labels of its spec name its person. The mob's record of the members
    /// this process built can only add to that (a build may name a person
    /// the spec does not); it never makes an agent whose record names a
    /// person less private, and it is never the only thing asked.
    fn is_private_agent(&self, mob: &MobHandle, agent: &AgentFacts) -> bool {
        crate::access::private_owner(&agent.spec.labels).is_some()
            || self.is_private_member(mob, &agent.name)
    }

    /// Whether the mob's record of the members this process built says the
    /// agent `name` is private to a person. The record knows only what was
    /// built or read here: what it does not know is not thereby public.
    fn is_private_member(&self, mob: &MobHandle, name: &str) -> bool {
        self.private_members.as_ref().is_some_and(|members| {
            core_member_name(name)
                .is_some_and(|member| members.is_private(mob.mob_id().as_str(), member.as_str()))
        })
    }

    /// Whether `requester` is shown the agent `name`, for the places that
    /// hold a name and no record: the same rule, after a read of the
    /// agent's record. A requester that is no agent and whose call has no
    /// view is shown every agent, so nothing of the record decides and it
    /// is not read. For every other caller a name whose record cannot be
    /// read is not shown.
    async fn sees_named(&self, mob: &MobHandle, requester: &ChangeRequester, name: &str) -> bool {
        if !self.view_shows(name) {
            return false;
        }
        if self.is_shown_every_agent(requester) {
            return true;
        }
        match self.agent(mob, name).await {
            Ok(Some(agent)) => self.sees(mob, requester, &agent),
            _ => false,
        }
    }

    /// Whether `requester` is shown every agent: a call that has no view
    /// and is no agent's (a call the host makes itself, for itself or for
    /// a person). It is the caller a create under a held name is told
    /// `name_taken` by whatever holds the name
    /// ([`Self::refuse_shown_taken_names`]), a record this build cannot
    /// read included, and so the caller that may be told a record cannot
    /// be read ([`Self::is_told_of_an_unreadable_record`]).
    fn is_shown_every_agent(&self, requester: &ChangeRequester) -> bool {
        self.seen.is_none() && !matches!(requester, ChangeRequester::Agent { .. })
    }

    /// Whether `requester` may be told that the record of the agent `name`
    /// exists and cannot be read by this build: the caller's view shows
    /// the name, the caller is shown every agent
    /// ([`Self::is_shown_every_agent`]: the judgment under which a create
    /// under the name is told `name_taken`, `taken_by` `unreadable`), and
    /// the name is held by a record this build cannot read. Every other
    /// caller learns nothing here: for it such a name is a name no agent
    /// holds. A read of the store that fails is no such record: nothing is
    /// then known of the name.
    async fn is_told_of_an_unreadable_record(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        name: &str,
    ) -> bool {
        if !self.view_shows(name) || !self.is_shown_every_agent(requester) {
            return false;
        }
        let Some(member) = core_member_name(name) else {
            return false;
        };
        match mob.identity_entry(&member) {
            Ok(IdentityEntryRead::Unreadable { .. }) => true,
            Ok(IdentityEntryRead::Entry(view)) if view.origin == IdentityEntryOrigin::Created => {
                matches!(
                    mob.identity_record(&view.identity).await,
                    Ok(Some(CreatedIdentityObservation::Unreadable { .. }))
                )
            }
            _ => false,
        }
    }

    /// [`Self::target`] for a read of an agent's tools and for a change
    /// that names its tool overrides. The answer is the same
    /// `identity_unknown` at `name`; a caller that may be told so
    /// ([`Self::is_told_of_an_unreadable_record`]) reads in its detail that
    /// the record exists and cannot be read, so that an operator who
    /// expected to see or set the agent's tools is not told the agent is
    /// gone. No kind and no member is added.
    async fn tools_target(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        name: &str,
    ) -> Result<AgentFacts, IdentityRefusal> {
        match self.target(mob, requester, name).await {
            Err(refusal)
                if refusal.kind == IdentityRefusalKind::IdentityUnknown
                    && self
                        .is_told_of_an_unreadable_record(mob, requester, name)
                        .await =>
            {
                Err(refusal.with_detail(RECORD_UNREADABLE_DETAIL))
            }
            answer => answer,
        }
    }

    /// `summary` as `requester` is shown it: who asked for the agent is
    /// left out when that is an agent the requester is not shown, and the
    /// operations open for it are the one it waits on its host for and the
    /// ones `held` names for it (the changes of it a person still decides).
    /// An agent is told no operation id: an id tells who asked.
    async fn shown_summary(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        mut summary: AgentSummary,
        held: &HeldOperations,
    ) -> AgentSummary {
        if matches!(requester, ChangeRequester::Agent { .. }) {
            summary.open_operations.clear();
        } else if let Some(held) = held.get(&summary.name) {
            summary.open_operations.extend(held.iter().cloned());
            summary.open_operations.sort();
            summary.open_operations.dedup();
        }
        let asked_by = summary
            .provenance
            .as_ref()
            .filter(|asked| asked.requester_kind == RequesterKind::Agent)
            .map(|asked| asked.requester.clone());
        if let Some(asked_by) = asked_by
            && !self.sees_named(mob, requester, &asked_by).await
        {
            summary.provenance = None;
        }
        summary
    }

    /// The operations the mob's held changes keep open, by the agent each
    /// names, for a read by `requester`: one listing of the decisions that
    /// are open or approved, nothing written and nobody woken. None is
    /// read for an agent, which is told no operation id, nor on a launch
    /// that holds no change.
    fn held_operations(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
    ) -> Result<HeldOperations, IdentityRefusal> {
        match &self.decisions {
            Some(decisions) if !matches!(requester, ChangeRequester::Agent { .. }) => {
                decisions.open_operations(mob)
            }
            _ => Ok(HeldOperations::new()),
        }
    }

    /// `record` as `requester` is shown it: its peers are the ones the
    /// requester is shown.
    async fn shown_record(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        mut record: AgentRecord,
        held: &HeldOperations,
    ) -> AgentRecord {
        let mut peers = Vec::with_capacity(record.peers.len());
        for peer in std::mem::take(&mut record.peers) {
            if self.sees_named(mob, requester, &peer).await {
                peers.push(peer);
            }
        }
        record.peers = peers;
        record.agent = self.shown_summary(mob, requester, record.agent, held).await;
        record
    }

    /// The cursor of a page whose last shown agent is `last`, when the mob
    /// has more after `next`: the mob's own for a requester that is shown
    /// every agent, and the last agent the requester was shown otherwise
    /// (a call that has a view, and an agent), so a cursor never names an
    /// agent the requester is not shown.
    fn cursor(
        &self,
        requester: &ChangeRequester,
        last: &str,
        next: &meerkat_mob::AgentIdentity,
    ) -> String {
        if self.seen.is_some() || matches!(requester, ChangeRequester::Agent { .. }) {
            last.to_owned()
        } else {
            identity_name_of_member(next)
        }
    }

    /// This family, of a mob whose runtime is governed when `governed`.
    #[must_use]
    pub(crate) fn on_governed_runtime(mut self, governed: bool) -> Self {
        self.governed_runtime = governed;
        self
    }

    /// This family, asking `hooks` for the host's own check of each
    /// request.
    #[must_use]
    pub(crate) fn with_host_hooks(mut self, hooks: Arc<dyn IdentityHostHooks>) -> Self {
        self.hooks = Some(hooks);
        self
    }

    /// This family, reading who is private to a person from `members`.
    #[must_use]
    pub(crate) fn with_private_members(mut self, members: Arc<dyn PrivateMembers>) -> Self {
        self.private_members = Some(members);
        self
    }

    /// This family, judging a memory switch by the launch's explicit
    /// answers on agent memory `profiles`.
    #[must_use]
    pub(crate) fn with_agent_memory_profiles(
        mut self,
        profiles: Arc<std::collections::BTreeMap<meerkat_mob::ProfileName, bool>>,
    ) -> Self {
        self.agent_memory_profiles = profiles;
        self
    }

    /// Whether the launch's answer on agent memory for `profile` of the
    /// mob of `definition` is a bound
    /// ([`crate::identity_first::agent_memory::ProfileMemoryAnswer::Bound`]):
    /// a memory enable is then neither taken by the write nor offered by
    /// the read.
    fn memory_bound(&self, definition: &meerkat_mob::MobDefinition, profile: &str) -> bool {
        memory_bound_for(&self.agent_memory_profiles, definition, profile)
    }

    /// Wait for the reads the mob's record of private members owes
    /// ([`PrivateMembers::owed_reads_awaited`]), before a call of the family
    /// that judges by that record ([`judges_by_private_members`]) asks it;
    /// a call that does not ask the record does not wait. A mob the host
    /// loads at its first use is read just after it is built, and the call
    /// can be the request that made the host load it: until that read has
    /// landed the record cannot tell whose any member of the mob is, and
    /// an answer given then would take a member nobody keeps apart for one
    /// private to a person. After the wait the record is asked as it
    /// stands: reads still owed at the bound keep such a member on the
    /// closed side, as before.
    async fn owed_reads_awaited(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        change: Option<&IdentityChangeSpec>,
    ) {
        if !judges_by_private_members(requester, change) {
            return;
        }
        if let Some(members) = &self.private_members {
            members.owed_reads_awaited(mob.mob_id().as_str()).await;
        }
    }

    /// Whether `requester` is a member private to a person: what its
    /// transport said, or what the requesting agent's own record says
    /// (the same rule its being shown to others goes by). A requester
    /// whose name no agent holds is private only when the mob's record of
    /// built members says so; it is refused for its name further on.
    async fn is_private(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
    ) -> Result<bool, IdentityRefusal> {
        if requester.is_private_member() {
            return Ok(true);
        }
        let ChangeRequester::Agent { identity, .. } = requester else {
            return Ok(false);
        };
        Ok(match self.agent(mob, identity).await? {
            Some(agent) => self.is_private_agent(mob, &agent),
            None => self.is_private_member(mob, identity),
        })
    }

    /// The agent `name`, as its record reads; `None` for a name no agent
    /// holds.
    async fn agent(
        &self,
        mob: &MobHandle,
        name: &str,
    ) -> Result<Option<AgentFacts>, IdentityRefusal> {
        let Some(member) = core_member_name(name) else {
            return Ok(None);
        };
        match mob.identity_entry(&member).map_err(read_failed)? {
            IdentityEntryRead::Entry(view) => self.agent_of_entry(mob, &view).await,
            // A name the identity runtime serves that the mob holds no entry
            // for is an agent its host configures all the same.
            IdentityEntryRead::NotAnEntry { .. } => Ok(self
                .configured_agent(name, AgentReadiness::Unseated, false)
                .await),
            _ => Ok(None),
        }
    }

    /// The agent of the entry `view`; `None` when its record is one this
    /// build cannot read.
    async fn agent_of_entry(
        &self,
        mob: &MobHandle,
        view: &IdentityEntryView,
    ) -> Result<Option<AgentFacts>, IdentityRefusal> {
        let name = identity_name_of_member(&view.identity);
        let readiness = readiness_of(mob, view);
        let archived = is_archived(view);
        if view.origin != IdentityEntryOrigin::Created {
            return Ok(self.configured_agent(&name, readiness, archived).await);
        }
        let record = match mob
            .identity_record(&view.identity)
            .await
            .map_err(read_failed)?
        {
            Some(CreatedIdentityObservation::Created(record)) => record,
            _ => return Ok(None),
        };
        let Some(spec) = record.spec.clone() else {
            return Ok(None);
        };
        let Some(spec_digest) = digest_of(&spec) else {
            return Ok(None);
        };
        let roster_listing_superseded = self.roster_listing_superseded(&name).await;
        // The create of an agent that waits for its host is open until the
        // host settles it: Core's entry says the agent waits, and its record
        // names the operation that wrote it first.
        let awaited = matches!(
            view.standing,
            EntryStanding::Unseated(UnseatedEntryCause::PreparationPending)
        )
        .then(|| OperationId::from_recorded(&record.provenance.operation_id))
        .flatten();
        Ok(Some(AgentFacts {
            name,
            spec_digest,
            revision: Some(record.revision),
            build_release_owed: Some(record.build_release_owed),
            configured: false,
            readiness,
            archived,
            provenance: provenance_of(&record),
            peers: record
                .owned_edges
                .iter()
                .map(|edge| identity_name_of_member(&edge.peer))
                .collect(),
            roster_listing_superseded,
            spec,
            awaited,
        }))
    }

    /// Whether the host's roster lists `name` while the agent is served
    /// from its record, as the identity runtime says: the roster's entry
    /// is not applied. It is the runtime's fact, read and never decided
    /// here; `false` once the runtime is gone.
    async fn roster_listing_superseded(&self, name: &str) -> bool {
        let (Some(identities), Ok(identity)) =
            (self.identities.upgrade(), AgentIdentity::parse(name))
        else {
            return false;
        };
        identities.roster_listing_superseded(&identity).await
    }

    /// The agent `name` as its host's configuration declares it: the spec
    /// the identity runtime registered for it, in the form its adoption
    /// would record. `None` for a name the runtime serves no agent under.
    async fn configured_agent(
        &self,
        name: &str,
        readiness: AgentReadiness,
        archived: bool,
    ) -> Option<AgentFacts> {
        let identity = AgentIdentity::parse(name).ok()?;
        let identities = self.identities.upgrade()?;
        let registered = identities.registered_spec(&identity).await.ok()?;
        let spec = row_spec(&registered.spec)?;
        let spec_digest = digest_of(&spec)?;
        Some(AgentFacts {
            name: name.to_owned(),
            spec,
            spec_digest,
            revision: None,
            build_release_owed: None,
            configured: true,
            readiness,
            archived,
            provenance: None,
            peers: Vec::new(),
            // An agent its host configures is served from the roster.
            roster_listing_superseded: false,
            awaited: None,
        })
    }

    /// The agent a read or a change of one agent names, or
    /// `identity_unknown` at `name`: for a name no agent holds, and for an
    /// agent `requester` is not shown, which nothing tells apart; an agent
    /// whose record cannot be read answers the same. A name the caller's
    /// view hides is not read. A name that is no agent name is
    /// `invalid_name`.
    async fn target(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        name: &str,
    ) -> Result<AgentFacts, IdentityRefusal> {
        if core_member_name(name).is_none() {
            return Err(IdentityRefusal::new(IdentityRefusalKind::InvalidName).at("name"));
        }
        if !self.view_shows(name) {
            return Err(unknown_agent("name"));
        }
        match self.agent(mob, name).await? {
            Some(agent) if self.sees(mob, requester, &agent) => Ok(agent),
            _ => Err(unknown_agent("name")),
        }
    }

    /// What normalization knows of `requester`: an agent's profile and
    /// authority labels are its own record's.
    async fn requester_facts(
        &self,
        mob: &MobHandle,
        policy: &IdentityCreationPolicy,
        requester: &ChangeRequester,
    ) -> Result<RequesterFacts, IdentityRefusal> {
        let mut facts = RequesterFacts::host("");
        facts.requester = requester.recorded();
        if let ChangeRequester::Agent { identity, .. } = requester {
            let agent = self
                .agent(mob, identity)
                .await?
                .ok_or_else(|| unknown_agent("requester"))?;
            facts.profile = Some(agent.spec.profile.as_str().to_owned());
            facts.authority_labels = agent.authority_labels(policy);
        }
        Ok(facts)
    }

    /// The mob's profiles: a request may name any of them.
    fn profiles(mob: &MobHandle) -> BTreeSet<String> {
        mob.definition()
            .profiles
            .keys()
            .map(|profile| profile.as_str().to_owned())
            .collect()
    }

    /// What normalization knows of the existing agents `names` name as
    /// peers: a name no agent holds is left out, and refused `peer_unknown`
    /// there. So is a name the caller's view hides, whose record is not
    /// read, an agent the view hides as its record reads, and an agent
    /// that is private to a person, which is nobody's peer whoever asks:
    /// nothing tells any of them from a name no agent holds.
    async fn peer_facts(
        &self,
        mob: &MobHandle,
        policy: &IdentityCreationPolicy,
        names: &[String],
    ) -> Result<BTreeMap<String, PeerFacts>, IdentityRefusal> {
        let mut peers = BTreeMap::new();
        for name in names {
            if peers.contains_key(name) || !self.view_shows(name) {
                continue;
            }
            if let Some(agent) = self.agent(mob, name).await?
                && self.view_shows_record(&agent)
                && !self.is_private_agent(mob, &agent)
            {
                peers.insert(name.clone(), agent.peer(policy));
            }
        }
        Ok(peers)
    }

    /// A governed runtime runs no first message: the first turn of a new
    /// agent has no requester, and a governed runtime admits only input its
    /// host governs, so the agent would be committed and never seated. A
    /// create that gives one is refused before anything is written.
    fn refuse_ungovernable_first_message(
        &self,
        change: &IdentityChangeSpec,
    ) -> Result<(), IdentityRefusal> {
        let Some(create) = change.create_agents() else {
            return Ok(());
        };
        if !self.governed_runtime {
            return Ok(());
        }
        match create
            .agents
            .iter()
            .position(|agent| agent.first_message.is_some())
        {
            Some(index) => Err(IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                feature: FIRST_MESSAGE_IN_GOVERNED_REALM.to_owned(),
            })
            .at(format!("agents[{index}].first_message"))
            .with_detail(
                "This mob's runtime is governed, and a first message has no requester its host \
                 could govern: create the agent without a first message and send it its first \
                 input through the host's governed ingress.",
            )),
            None => Ok(()),
        }
    }

    /// A move into a profile its host prepares is refused when it is asked:
    /// the host prepares an agent of such a profile before its first use,
    /// which a move cannot give an agent that exists already. The request
    /// was normalized first, so what its rules deny, and a spec that moved,
    /// are refused as such; this refusal then comes before anything is
    /// held, so nobody is asked to decide a move that could only be
    /// refused, and a plan of the move answers it too. An agent its host
    /// configures is answered `owner_read_only` further on, as every
    /// run-time change of it is. The seam refuses the same move again when
    /// a change is carried out.
    fn refuse_move_into_prepared_profile(
        policy: &IdentityCreationPolicy,
        target: &AgentFacts,
        update: &UpdateAgent,
    ) -> Result<(), IdentityRefusal> {
        let Some(profile) = update.set.profile.as_deref() else {
            return Ok(());
        };
        let prepared = policy
            .preparations()
            .get(profile)
            .is_some_and(|rule| rule.mode() != PreparationMode::None);
        if prepared && !target.configured && profile != target.spec.profile.as_str() {
            return Err(move_into_prepared_profile());
        }
        Ok(())
    }

    /// `proposer` and `source_evidence` are the host plane's: what a host
    /// attests of a request it relays. A person and an agent state
    /// neither; a request of theirs that carries one is refused at the
    /// member, and nothing of it is recorded or shown to an approver.
    fn refuse_host_plane_members(
        requester: &ChangeRequester,
        change: &IdentityChangeSpec,
    ) -> Result<(), IdentityRefusal> {
        if matches!(requester, ChangeRequester::Host { .. }) {
            return Ok(());
        }
        let envelope = change.envelope();
        let member = if envelope.proposer.is_some() {
            "proposer"
        } else if envelope.source_evidence.is_some() {
            "source_evidence"
        } else {
            return Ok(());
        };
        Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Conflicting,
        })
        .at(member))
    }

    /// The plan and execution of a held choice both check the live builder
    /// and the route of the retained session before anything is committed.
    async fn check_model_update(
        &self,
        mob: &MobHandle,
        target: &AgentFacts,
        change: &super::AgentModelChange,
    ) -> Result<(), IdentityRefusal> {
        self.models
            .on(mob)
            .check_update(target.spec.profile.as_str(), change)
            .await?;
        let spec = change.apply(target.spec.clone());
        if spec.model_override() == target.spec.model_override() {
            return Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Empty,
            })
            .at(if spec.model_override().is_some() {
                "set.model"
            } else {
                "set.clear_model"
            })
            .with_detail("The agent already has this model selection."));
        }
        mob.check_identity_model_update(&spec)
            .await
            .map_err(read_failed)
    }

    /// Normalize the change `call` asks, asked by `requester`, against
    /// `policy`. The call says whether the caller's surface refuses it
    /// every change of tools, and the caller's view, where the family is
    /// one caller's view of it, says whose tools it may change.
    async fn judge(
        &self,
        mob: &MobHandle,
        policy: &IdentityCreationPolicy,
        requester: &ChangeRequester,
        call: &IdentityChangeCall,
    ) -> Result<Judged, IdentityRefusal> {
        let change = &call.change;
        Self::refuse_host_plane_members(requester, change)?;
        self.refuse_ungovernable_first_message(change)?;
        let mut facts = self.requester_facts(mob, policy, requester).await?;
        facts.tools_by_surface = call.tools_by_surface;
        // The caller's view answers whose tools its surface lets it
        // change, agent by agent.
        facts.tools_view = self.seen.clone().map(ToolsView);
        let envelope = change.envelope();
        match change {
            IdentityChangeSpec::Create(create)
            | IdentityChangeSpec::CreateWithModels(super::CreateWithModels { create, .. }) => {
                let mut specs = create.to_create_specs()?;
                // The single tools as the request wrote them, agent by
                // agent, before the fit leaves any out.
                let written: Vec<Vec<String>> = specs
                    .iter()
                    .map(|spec| {
                        spec.tool_overrides
                            .as_ref()
                            .map(|set| set.tools.clone())
                            .unwrap_or_default()
                    })
                    .collect();
                for (index, spec) in specs.iter_mut().enumerate() {
                    Self::fit_tool_overrides(
                        mob,
                        requester,
                        &FittedAgent {
                            profile: spec.spec.profile.as_str(),
                            memory_bound: self
                                .memory_bound(mob.definition(), spec.spec.profile.as_str()),
                            stored: None,
                            held_tools: None,
                            hosted: false,
                        },
                        &mut spec.tool_overrides,
                        &format!("agents[{index}].tool_overrides"),
                    )?;
                }
                // The peers that are no agent of this create: agents of the
                // mob, read once each.
                let named: Vec<String> = {
                    let created: BTreeSet<&String> =
                        create.agents.iter().map(|agent| &agent.name).collect();
                    create
                        .agents
                        .iter()
                        .flat_map(|agent| agent.peers.iter())
                        .filter(|peer| !created.contains(peer))
                        .cloned()
                        .collect()
                };
                let peers = self.peer_facts(mob, policy, &named).await?;
                let mut normalized = normalize_create(
                    policy,
                    &RequestContext {
                        requester: &facts,
                        profiles: &Self::profiles(mob),
                        peers: &peers,
                    },
                    envelope,
                    &specs,
                )?;
                self.admit_created_tool_choices(
                    &facts,
                    &create.agents,
                    &written,
                    &normalized.request,
                )?;
                if let IdentityChangeSpec::CreateWithModels(request) = change {
                    self.models
                        .bind(mob, policy, request, &mut normalized.request)
                        .await?;
                }
                Ok(Judged {
                    normalized: normalized.into(),
                    configured_target: false,
                    roster_listing_superseded: false,
                })
            }
            IdentityChangeSpec::Update(update) => {
                let target = if update.set.tool_overrides.is_some() {
                    self.tools_target(mob, requester, &update.name).await?
                } else {
                    self.target(mob, requester, &update.name).await?
                };
                let mut spec = update.to_update_spec(policy, &target.spec.labels)?;
                // The overrides are fitted to the profile the agent is of
                // after the update.
                let profile = spec
                    .set
                    .profile
                    .as_ref()
                    .map_or(
                        target.spec.profile.as_str(),
                        meerkat_mob::ProfileName::as_str,
                    )
                    .to_owned();
                // What the record holds is no new write, unless the update
                // moves the agent: then every family it names is judged on
                // the new profile.
                let held = row_tool_overrides(&target.spec);
                let stored = (profile == target.spec.profile.as_str()).then(|| held.clone());
                let written: Vec<String> = spec
                    .set
                    .tool_overrides
                    .as_ref()
                    .map(|set| set.tools.clone())
                    .unwrap_or_default();
                Self::fit_tool_overrides(
                    mob,
                    requester,
                    &FittedAgent {
                        profile: &profile,
                        memory_bound: self.memory_bound(mob.definition(), &profile),
                        stored: stored.as_ref(),
                        held_tools: Some(held.tools()),
                        hosted: target.spec.is_hosted(),
                    },
                    &mut spec.set.tool_overrides,
                    "set.tool_overrides",
                )?;
                let peers = self.peer_facts(mob, policy, &update.peers_add).await?;
                let normalized: NormalizedChange = normalize_any_update(
                    policy,
                    &RequestContext {
                        requester: &facts,
                        profiles: &Self::profiles(mob),
                        peers: &peers,
                    },
                    envelope,
                    &target.entry(policy),
                    &spec,
                )?
                .into();
                self.admit_changed_tool_choice(
                    &facts,
                    &target.spec,
                    &written,
                    normalized.request(),
                )?;
                Self::refuse_move_into_prepared_profile(policy, &target, update)?;
                // Model choices live on runtime-created rows. Looking up a host
                // configuration there would mask the owner's read-only refusal
                // with an unknown-identity error.
                if !target.configured
                    && let RequestAction::Update(update) = &normalized.request().action
                {
                    if let Some(profile) = &update.profile {
                        mob.check_identity_model_move(&target.spec.identity, &profile.to)
                            .await
                            .map_err(read_failed)?;
                    }
                    if let Some(model) = &update.model {
                        self.check_model_update(mob, &target, model).await?;
                    }
                }
                Ok(Judged::of(normalized, &target))
            }
            IdentityChangeSpec::Archive(agent) => {
                let target = self.target(mob, requester, &agent.name).await?;
                let normalized = normalize_archive(
                    policy,
                    &facts,
                    envelope,
                    &target.entry(policy),
                    &agent.to_archive(),
                )?;
                Ok(Judged::of(normalized, &target))
            }
            IdentityChangeSpec::Unarchive(agent) => {
                let target = self.target(mob, requester, &agent.name).await?;
                let normalized = normalize_unarchive(
                    policy,
                    &facts,
                    envelope,
                    &target.entry(policy),
                    &agent.to_unarchive(),
                )?;
                Ok(Judged::of(normalized, &target))
            }
            IdentityChangeSpec::Remove(agent) => {
                let target = self.target(mob, requester, &agent.name).await?;
                let normalized = normalize_remove(
                    policy,
                    &facts,
                    envelope,
                    &target.entry(policy),
                    &agent.to_remove(),
                )?;
                Ok(Judged::of(normalized, &target))
            }
            IdentityChangeSpec::Adopt(agent) => {
                let target = self.target(mob, requester, &agent.name).await?;
                let normalized = normalize_adopt(
                    policy,
                    &facts,
                    envelope,
                    &target.entry(policy),
                    &agent.to_adopt(),
                )?;
                Ok(Judged::of(normalized, &target))
            }
        }
    }

    /// The refusal of `request`, asked by `requester`, under the policy
    /// the launch has now: `change_denied` when its rules deny one of the
    /// change classes the request touches (or the launch has no policy),
    /// the denial of a change of tools when its rules for one no longer
    /// give the requester the change of tools the request makes, and
    /// `None` when they allow it or hold it for a person. What is asked is
    /// what the request was judged for when it was asked: a create that
    /// gives an agent tool overrides is a create and a change of that
    /// agent's tools here too ([`created_with_tools`]), so rules that no
    /// longer admit the change of tools refuse the whole create. The
    /// agents are read as they stand now; a request whose agent is gone is
    /// left to Core's commit, which refuses it under its own kind.
    async fn denied_now(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: &IdentityRequest,
    ) -> Option<IdentityRefusal> {
        let Some(policy) = self.policy.as_deref() else {
            return Some(no_policy(IdentityRefusalKind::ChangeDenied {
                change: ChangeClass::Create,
            }));
        };
        let facts = match self.requester_facts(mob, policy, requester).await {
            Ok(facts) => facts,
            Err(refusal) => return Some(refusal),
        };
        if let Err(refusal) = self.models.recheck(mob, policy, request).await {
            return Some(refusal);
        }
        let authority = |labels: &BTreeMap<String, String>| -> BTreeMap<String, String> {
            labels
                .iter()
                .filter(|(key, _)| policy.authority_field(key).is_some())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        };
        // The agents the rules select, by name: each with its profile and
        // its authority labels.
        let mut selected: Vec<(String, String, BTreeMap<String, String>)> = Vec::new();
        // Whether an update changes its agent's tools, and for which of its
        // targets the rules for a change of tools are asked, as the
        // agent's record stands now.
        let mut update_tools = None;
        let mut model_move = None;
        let classes: BTreeSet<ChangeClass> = match &request.action {
            RequestAction::Create { identities } => {
                for created in identities {
                    selected.push((
                        created.spec.identity.as_str().to_owned(),
                        created.spec.profile.as_str().to_owned(),
                        authority(&created.spec.labels),
                    ));
                }
                BTreeSet::from([ChangeClass::Create])
            }
            RequestAction::Update(update) => {
                let current = match self.agent(mob, &update.identity).await {
                    Ok(Some(current)) => current,
                    Ok(None) => return None,
                    Err(error) => return Some(error),
                };
                if !current.configured
                    && let Some(model) = &update.model
                {
                    if let Err(refusal) =
                        model.check_offer(policy, &request.requester, current.spec.profile.as_str())
                    {
                        return Some(refusal);
                    }
                    if let Err(refusal) = self.check_model_update(mob, &current, model).await {
                        return Some(refusal);
                    }
                }
                let labels_now = current.authority_labels(policy);
                selected.push((
                    current.name.clone(),
                    current.spec.profile.as_str().to_owned(),
                    labels_now.clone(),
                ));
                // The agent as the update leaves it, too.
                selected.push((
                    current.name.clone(),
                    update.profile.as_ref().map_or_else(
                        || current.spec.profile.as_str().to_owned(),
                        |change| change.to.as_str().to_owned(),
                    ),
                    update.authority_fields.clone().unwrap_or(labels_now),
                ));
                update_tools = update.tools_targets(&row_tool_overrides(&current.spec));
                if !current.configured
                    && let Some(profile) = &update.profile
                {
                    model_move = Some((current.spec.identity, &profile.to));
                }
                update.change_classes()
            }
            RequestAction::Archive { identity, .. } | RequestAction::Unarchive { identity, .. } => {
                let current = self.agent(mob, identity).await.ok().flatten()?;
                selected.push((
                    current.name.clone(),
                    current.spec.profile.as_str().to_owned(),
                    current.authority_labels(policy),
                ));
                BTreeSet::from([ChangeClass::Archive])
            }
            RequestAction::Remove { identity, .. } => {
                let current = self.agent(mob, identity).await.ok().flatten()?;
                selected.push((
                    current.name.clone(),
                    current.spec.profile.as_str().to_owned(),
                    current.authority_labels(policy),
                ));
                BTreeSet::from([ChangeClass::Remove])
            }
            RequestAction::Adopt { identity, .. } => {
                let current = self.agent(mob, identity).await.ok().flatten()?;
                selected.push((
                    current.name.clone(),
                    current.spec.profile.as_str().to_owned(),
                    current.authority_labels(policy),
                ));
                BTreeSet::from([ChangeClass::Adopt])
            }
        };
        let targets: Vec<PlanTarget<'_>> = selected
            .iter()
            .map(|(identity, profile, labels)| PlanTarget {
                identity,
                profile,
                authority_labels: labels,
            })
            .collect();
        // The identities whose tools the request changes, as the rules
        // select them: the ones a create gives a set, and an update's
        // agent as it is, as it leaves, or both.
        let tools: Vec<PlanTarget<'_>> = match &request.action {
            RequestAction::Create { identities } => created_with_tools(identities, &targets),
            _ => update_tools.map_or_else(Vec::new, |tools| tools.of(&targets).to_vec()),
        };
        let asked = PlanRequest {
            classes: &classes,
            targets: &targets,
            raise: false,
            authority_field: None,
        };
        let denied = match (classes.is_empty(), tools.is_empty()) {
            (_, true) => plan_approval(policy.approval(), &facts, &asked).err(),
            (true, false) => plan_tools_approval(policy.approval(), &facts, &tools).err(),
            (false, false) => {
                plan_approval_with_tools(policy.approval(), &facts, &asked, &tools).err()
            }
        };
        if denied.is_none()
            && let Some((identity, destination)) = model_move
        {
            return mob
                .check_identity_model_move(&identity, destination)
                .await
                .err()
                .map(read_failed);
        }
        denied
    }

    /// The receipt of the change that committed as `operation_id`, if one
    /// did.
    async fn receipt(
        mob: &MobHandle,
        operation_id: &OperationId,
    ) -> Result<Option<IdentityChangeReceipt>, IdentityRefusal> {
        match mob.identity_operation(operation_id.as_str()).await {
            Ok(receipt) => Ok(receipt),
            // A storage composition that commits no change holds no receipt.
            Err(MobError::IdentityChangeRefused {
                refusal: IdentityChangeRefusal::StorageUnsupported,
            }) => Ok(None),
            Err(error) => Err(read_failed(error)),
        }
    }

    /// The answer of a change whose operation committed before, with
    /// `receipt`: its outcome again, when the change is the one that
    /// committed. Another change kind, other agents, or a request whose
    /// normalized form differs is `operation_reused`. A request that can no
    /// longer be normalized because its own commit moved the agent (its
    /// spec digest, its removal) is the same request, replayed.
    async fn replayed(
        &self,
        mob: &MobHandle,
        policy: &IdentityCreationPolicy,
        requester: &ChangeRequester,
        call: &IdentityChangeCall,
        receipt: &IdentityChangeReceipt,
    ) -> Result<IdentityOutcome, IdentityRefusal> {
        let reused = || IdentityRefusal::new(IdentityRefusalKind::OperationReused);
        let committed: BTreeSet<String> = receipt
            .identities
            .iter()
            .map(|entry| identity_name_of_member(&entry.identity))
            .collect();
        if receipt.change != receipt_kind(&call.change) || committed != named_agents(&call.change) {
            return Err(reused());
        }
        match self.judge(mob, policy, requester, call).await {
            Ok(judged) => {
                let digest = judged
                    .normalized
                    .request()
                    .request_digest()
                    .map_err(|_| reused())?;
                if digest.as_str() != receipt.request_digest {
                    return Err(reused());
                }
            }
            Err(refusal)
                if matches!(
                    refusal.kind,
                    IdentityRefusalKind::StaleSpec { .. } | IdentityRefusalKind::IdentityUnknown
                ) =>
            {
                if let IdentityChangeSpec::Update(update) = &call.change
                    && (update.set.model.is_some() || update.set.clear_model)
                {
                    let target = self.target(mob, requester, &update.name).await?;
                    let spec = update.to_update_spec(policy, &target.spec.labels)?;
                    let mut facts = self.requester_facts(mob, policy, requester).await?;
                    facts.tools_by_surface = call.tools_by_surface;
                    facts.tools_view = self.seen.clone().map(ToolsView);
                    let digest = super::request::replay_update_digest(
                        policy,
                        &RequestContext {
                            requester: &facts,
                            profiles: &Self::profiles(mob),
                            peers: &self.peer_facts(mob, policy, &update.peers_add).await?,
                        },
                        update.envelope(),
                        &target.entry(policy),
                        &spec,
                    );
                    if digest.is_none_or(|digest| digest.as_str() != receipt.request_digest) {
                        return Err(reused());
                    }
                }
            }
            Err(refusal) => return Err(refusal),
        }
        match committed_outcome(mob, &call.operation_id).await {
            // The identity outcome is Core's recorded fact. The schedule
            // owner reports the work this attempt actually performed.
            Ok(Some(outcome)) => Ok(self
                .follow_schedules_again(mob, &call.change, requester, outcome)
                .await),
            Ok(None) => Err(reused()),
            Err(error) => Err(unsettled(&call.operation_id, &error)),
        }
    }

    /// One change, through the steps of the module docs.
    async fn changed(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        call: &IdentityChangeCall,
    ) -> Result<IdentityOutcome, IdentityRefusal> {
        // A launch without an identity policy changes no agent: it reads
        // nothing and writes nothing here.
        let Some(policy) = self.policy.as_deref() else {
            return Err(no_policy_for(&call.change));
        };
        let capture = self.executor.core.capture.as_deref();
        if let Some(capture) = capture
            && !capture.admits(mob, requester, call)
        {
            return Err(capture_unavailable());
        }
        // Where the change is judged by the mob's record of private members
        // (an agent's by its asker and its targets, anyone's by its peers),
        // the reads that record owes come first.
        self.owed_reads_awaited(mob, requester, Some(&call.change))
            .await;
        if self.is_private(mob, requester).await? {
            return Err(IdentityRefusal::new(IdentityRefusalKind::PrivateRequester));
        }
        // A call attributed to another agent than its session's member is
        // refused here, before a receipt is read and before anything is
        // held: nobody is asked to decide it.
        if let Some(refusal) = requester.refused_by_its_session(mob).await {
            return Err(refusal);
        }
        self.drive_owed_seats(mob);
        if let Some(receipt) = Self::receipt(mob, &call.operation_id).await? {
            if capture.is_some() {
                return Err(IdentityRefusal::new(IdentityRefusalKind::OperationReused));
            }
            return self.replayed(mob, policy, requester, call, &receipt).await;
        }
        // An operation a decision holds, or held, answers that decision as
        // it stands to the request the decision holds, and
        // `operation_reused` to any other request under it, of whatever
        // change kind. Nothing is held or committed beside the decision.
        //
        // The request is judged first, because only a normalized request
        // can be compared with the held one. But the judgment is of the
        // mob, the definition and the policy as they are now, and the held
        // request was judged when it was held: what the judgment says now
        // is asked when the decision is carried out, and it never answers
        // the held request asked again.
        // - A request the judgment refuses now has no normalized form to
        //   compare. All that can be told of it is its change kind, the
        //   agents it names and the tool overrides it names, so it answers
        //   the decision as it stands when the kind and the agents are the
        //   held request's and it names no other tool overrides: that is
        //   the held request asked
        //   again after the policy, the definition or an agent it names
        //   moved, or after a read the judgment needs failed. Another
        //   request of that kind over those agents that cannot be judged
        //   reads the same state, since the two cannot be told apart; it
        //   holds and writes nothing. One that names tool overrides other
        //   than the held request's can be told apart: it is answered what
        //   the judgment answered it. A request of another kind, or one
        //   that names other agents, is not the held one and is
        //   `operation_reused`, whatever the judgment refused it for.
        // - A request that normalizes is compared before the two checks
        //   below are asked again: the held one answers its decision, and
        //   any other is answered by the checks and then
        //   `operation_reused`. A decision that ended answers for good
        //   here, whatever is asked under it.
        let held = match &self.decisions {
            Some(decisions) => decisions.held(mob, &call.operation_id).await?,
            None => None,
        };
        if capture.is_some() && held.is_some() {
            return Err(IdentityRefusal::new(IdentityRefusalKind::OperationReused));
        }
        let judged = match self.judge(mob, policy, requester, call).await {
            Ok(judged) => judged,
            Err(refusal) => {
                return match held {
                    None => Err(refusal),
                    // The held request's kind and agents, with tool
                    // overrides other than the ones it holds: another
                    // request, answered what the judgment answered it.
                    Some(state)
                        if self.names_the_held_change(&state, call)
                            && self.names_other_tool_overrides(&state, &call.change) =>
                    {
                        Err(refusal)
                    }
                    Some(state) if self.names_the_held_change(&state, call) => Ok(state),
                    Some(_) => Err(IdentityRefusal::new(IdentityRefusalKind::OperationReused)),
                };
            }
        };
        let request = judged.normalized.request();
        let held = match held {
            Some(state) if self.same_as_held(&state, request).is_ok() => return Ok(state),
            held => held,
        };
        let adopts_or_creates = matches!(
            request.action,
            RequestAction::Adopt { .. } | RequestAction::Create { .. }
        );
        if judged.configured_target && !adopts_or_creates {
            return Err(IdentityRefusal::new(IdentityRefusalKind::OwnerReadOnly).at("name"));
        }
        if let Some(hooks) = &self.hooks {
            hooks.validate(request)?;
        }
        if held.is_some() {
            return Err(IdentityRefusal::new(IdentityRefusalKind::OperationReused));
        }
        self.refuse_while_owning_mobs(mob, requester, &call.operation_id, request)
            .await?;
        let Some(consent) = consent_of_outcome(judged.normalized.outcome()) else {
            // A hold would outlive the authenticated selection. Never
            // queue the edit as an ordinary unattributed change instead.
            if capture.is_some() {
                return Err(IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                    feature: "retaining an instruction source through approval".to_owned(),
                }));
            }
            // A change of tools asked under a person's right is not held.
            if let Some(refusal) = not_held_under_a_right(call.tools_by_surface, &judged.normalized)
            {
                return Err(refusal);
            }
            // A person decides: the change is held, and nothing is written
            // but its decision. A create under a taken name that its
            // requester is shown is refused first: nobody is asked to
            // decide it.
            return match &self.decisions {
                Some(decisions) => {
                    self.refuse_shown_taken_names(mob, requester, &call.change)
                        .await?;
                    Ok(decisions
                        .hold_change(
                            mob,
                            &call.operation_id,
                            request,
                            judged.normalized.outcome(),
                            judged.normalized.timeout_ms(),
                        )
                        .await)
                }
                None => Err(IdentityRefusal::new(
                    IdentityRefusalKind::ApprovalUnavailable,
                )),
            };
        };
        // How the host prepares an agent of each profile is the launch
        // executor's to add: a change a person approved commits through
        // the same executor and gets the same.
        let commit = ChangeCommit::new(mob, &call.operation_id, requester, consent, request)
            .of_configured_target(judged.configured_target);
        let committed = self
            .executor
            .commit(commit)
            .await
            .map_err(|error| unsettled(&call.operation_id, &error))?;
        Ok(committed.outcome)
    }

    /// The settle of one agent's preparation: Core's, through the seam.
    /// A launch without an identity policy settles nothing, as it changes
    /// nothing. Core says which agent awaits a preparation; for one that
    /// awaits none, a name no agent holds is told apart here
    /// (`identity_unknown`), as every change of one agent answers it.
    async fn settled(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        call: &SettlePreparationCall,
    ) -> Result<IdentityOutcome, IdentityRefusal> {
        if self.policy.is_none() {
            return Err(no_policy(IdentityRefusalKind::ChangeDenied {
                change: ChangeClass::Create,
            }));
        }
        // One request id names one operation, held or committed: an
        // operation a decision holds, or held, is that change's, and a
        // settle is never committed beside it.
        if let Some(decisions) = &self.decisions
            && decisions.held(mob, &call.operation_id).await?.is_some()
        {
            return Err(IdentityRefusal::new(IdentityRefusalKind::OperationReused));
        }
        let settle = PreparationSettle::new(mob, &call.operation_id, requester, &call.name);
        let committed = self
            .executor
            .settle_preparation(settle)
            .await
            .map_err(|error| unsettled(&call.operation_id, &error))?;
        let refusal = match committed.outcome {
            IdentityOutcome::Refused(refusal) => refusal,
            outcome => return Ok(outcome),
        };
        if matches!(refusal.kind, IdentityRefusalKind::PreparationNotPending)
            && self.agent(mob, &call.name).await?.is_none()
        {
            return Err(unknown_agent("name"));
        }
        Err(refusal)
    }

    /// The page of the mob's agents `list` names, as `requester` is shown
    /// them.
    async fn list(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        list: &ListAgents,
    ) -> Result<AgentPage, IdentityRefusal> {
        let after = match &list.after {
            Some(after) => Some(core_member_name(after).ok_or_else(|| {
                IdentityRefusal::new(IdentityRefusalKind::InvalidName).at("after")
            })?),
            None => None,
        };
        let mut after = after;
        let mut agents: Vec<AgentSummary> = Vec::new();
        let held = self.held_operations(mob, requester)?;
        // A page of the mob none of whose agents is shown (filtered out, or
        // not the caller's to see) is passed over: the caller's page starts
        // further on.
        let next = loop {
            let page = mob
                .identity_entries(after.as_ref(), PAGE_MAX)
                .map_err(read_failed)?;
            for view in &page.entries {
                let Some(agent) = self.agent_of_entry(mob, view).await? else {
                    unreadable(view);
                    continue;
                };
                if !self.sees(mob, requester, &agent) || (agent.archived && !list.include_archived)
                {
                    continue;
                }
                if list
                    .profile
                    .as_deref()
                    .is_some_and(|profile| profile != agent.spec.profile.as_str())
                {
                    continue;
                }
                agents.push(
                    self.shown_summary(mob, requester, agent.summary(), &held)
                        .await,
                );
            }
            match (page.next, agents.last()) {
                (Some(next), Some(last)) => {
                    break Some(self.cursor(requester, &last.name, &next));
                }
                (Some(next), None) => after = Some(next),
                (None, _) => break None,
            }
        };
        Ok(AgentPage { agents, next })
    }

    /// The best verdict the create planner gives any agent of `profile`.
    /// Ask about an unlisted name first and keep it on ties, including
    /// its cause if every create is refused.
    fn profile_entry(
        policy: &IdentityCreationPolicy,
        facts: &RequesterFacts,
        profile: String,
    ) -> DirectoryProfile {
        let ask = |name: &str, labels: &BTreeMap<String, String>| {
            Self::create_entry(policy, facts, &profile, name, labels)
        };
        let empty = BTreeMap::new();
        let mut best = ask("", &empty);
        if matches!(best.verdict, DirectoryVerdict::Allowed) {
            return best;
        }

        // Two names listed by exactly the same rules match identically
        // under every choice of labels. Keep one name per such group.
        let mut memberships = BTreeMap::<&str, Vec<_>>::new();
        let mut decisions = BTreeSet::new();
        let mut bases = BTreeSet::new();
        let mut tightenings = BTreeSet::new();
        for (id, rule) in policy.approval().rules().iter().enumerate() {
            let Some((names, labels)) = rule.told_apart_for_a_create(facts, &profile) else {
                continue;
            };
            // Only declared authority fields reach the planner on a create.
            if !labels.iter().all(|(key, value)| {
                policy
                    .authority_field(key)
                    .is_some_and(|field| field.allows(value))
            }) {
                continue;
            }
            for name in names {
                memberships.entry(name).or_default().push(id);
            }
            let tightens = policy.approval().names_agents_only_to_tighten() && rule.names_agents();
            if rule.outcome().kind() == super::config::ApprovalKind::RequireApproval {
                if !labels.is_empty() {
                    decisions.insert(labels);
                }
                if tightens {
                    tightenings.insert(labels);
                }
            } else if !tightens && !labels.is_empty() {
                bases.insert(labels);
            }
        }
        // A selector can list names a create rejects, such as runtime
        // aliases. Keep looking until the group has one valid name.
        let mut representatives = BTreeMap::new();
        for (name, rules) in memberships {
            if let std::collections::btree_map::Entry::Vacant(group) = representatives.entry(rules)
                && core_member_name(name).is_some()
            {
                group.insert(name);
            }
        }
        for &name in representatives.values() {
            let entry = ask(name, &empty);
            if matches!(entry.verdict, DirectoryVerdict::Allowed) {
                return entry;
            }
            if generosity(&entry.verdict) > generosity(&best.verdict) {
                best = entry;
            }
        }
        // An authority field requires a decision, so labels can only
        // improve on a refusal. The first decision ends this search.
        if !matches!(best.verdict, DirectoryVerdict::NotAllowed { .. }) {
            return best;
        }

        // Selectors only add conditions. Keep the labels of the rule
        // giving the decision and removing any others cannot add a denial
        // or a conflicting approver. Beside the launch mob a rule by name
        // can only tighten, so also keep the labels of one rule it can
        // tighten. If it tightens the default, no extra labels are needed.
        // Merge each pair once, not once per name. A conflicting key keeps
        // one legal value; the planner still checks both rules itself.
        let mut candidates: BTreeSet<_> = decisions.into_iter().cloned().collect();
        for labels in tightenings {
            for &base in &bases {
                let mut together = base.clone();
                together.extend(labels.clone());
                candidates.insert(together);
            }
        }
        for labels in candidates {
            for name in std::iter::once("").chain(representatives.values().copied()) {
                let entry = ask(name, &labels);
                if matches!(entry.verdict, DirectoryVerdict::NeedsDecision { .. }) {
                    return entry;
                }
            }
        }
        best
    }

    /// The entry of `profile` as the rules of `policy` answer a create by
    /// `facts` of the agent `identity` (an agent no rule names for `""`)
    /// whose create sets the authority fields `authority`.
    fn create_entry(
        policy: &IdentityCreationPolicy,
        facts: &RequesterFacts,
        profile: &str,
        identity: &str,
        authority: &BTreeMap<String, String>,
    ) -> DirectoryProfile {
        let classes = BTreeSet::from([ChangeClass::Create]);
        let targets = [PlanTarget {
            identity,
            profile,
            authority_labels: authority,
        }];
        let planned = plan_approval_told(
            policy.approval(),
            facts,
            &PlanRequest {
                classes: &classes,
                targets: &targets,
                raise: false,
                // A create that sets an authority field is planned with the
                // field, as the create call plans it: it needs a person's
                // decision whatever a rule gives.
                authority_field: authority.keys().next().map(String::as_str),
            },
        );
        match planned {
            Ok(plan) => {
                let verdict = match plan.outcome {
                    PlannedOutcome::Allow | PlannedOutcome::Notify { .. } => {
                        DirectoryVerdict::Allowed
                    }
                    _ => DirectoryVerdict::NeedsDecision { lines: Vec::new() },
                };
                DirectoryProfile::new(profile, verdict)
            }
            Err(refused) => match directory_cause(&refused) {
                Some(cause) => DirectoryProfile::not_allowed(profile, cause),
                None => {
                    DirectoryProfile::new(profile, DirectoryVerdict::NotAllowed { reason: None })
                }
            },
        }
    }

    /// The page of what `requester` may name `directory` names, with who
    /// `requester` is for the host's rules. Without a policy nothing may be
    /// named: every entry is not allowed, and every profile's entry says
    /// that the launch has no policy.
    async fn directory(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        directory: &ReadDirectory,
    ) -> Result<DirectoryPage, IdentityRefusal> {
        let rules = match self.policy.as_deref() {
            Some(policy) => Some((policy, self.requester_facts(mob, policy, requester).await?)),
            None => None,
        };
        let query = directory.query.as_deref().map(str::to_lowercase);
        let query = query.as_deref();
        // The mob's profiles are few and are named on the first page.
        let profiles = if directory.after.is_none() {
            Self::profiles(mob)
                .into_iter()
                .filter(|profile| query_selects(query, profile, None))
                .map(|profile| match &rules {
                    Some((policy, facts)) => Self::profile_entry(policy, facts, profile),
                    None => DirectoryProfile::not_allowed(profile, DirectoryCause::NoPolicy),
                })
                .collect()
        } else {
            Vec::new()
        };
        let after = match &directory.after {
            Some(after) => Some(core_member_name(after).ok_or_else(|| {
                IdentityRefusal::new(IdentityRefusalKind::InvalidName).at("after")
            })?),
            None => None,
        };
        let mut after = after;
        let mut peers: Vec<DirectoryPeer> = Vec::new();
        let next = loop {
            let page = mob
                .identity_entries(after.as_ref(), PAGE_MAX)
                .map_err(read_failed)?;
            for view in &page.entries {
                let Some(agent) = self.agent_of_entry(mob, view).await? else {
                    unreadable(view);
                    continue;
                };
                if agent.archived
                    || !self.sees(mob, requester, &agent)
                    || !query_selects(query, &agent.name, agent.spec.display_name.as_deref())
                {
                    continue;
                }
                peers.push(Self::directory_peer(
                    rules.as_ref().map(|(policy, _)| *policy),
                    &agent,
                ));
            }
            match (page.next, peers.last()) {
                (Some(next), Some(last)) => {
                    break Some(self.cursor(requester, &last.name, &next));
                }
                (Some(next), None) => after = Some(next),
                (None, _) => break None,
            }
        };
        Ok(DirectoryPage {
            requester: Some(DirectoryRequester::of(&requester.recorded())),
            profiles,
            peers,
            next,
        })
    }

    /// The directory entry of `agent` as a peer, under `policy`'s peer
    /// rules; not allowed without a policy.
    fn directory_peer(
        policy: Option<&IdentityCreationPolicy>,
        agent: &AgentFacts,
    ) -> DirectoryPeer {
        let verdict = match policy {
            Some(policy) => match evaluate_peer(policy.peers(), &agent.name, &agent.peer(policy)) {
                PeerVerdict::Allowed { .. } => DirectoryVerdict::Allowed,
                PeerVerdict::NeedsApproval { reason, .. } => DirectoryVerdict::NeedsDecision {
                    lines: reason.into_iter().collect(),
                },
                PeerVerdict::Denied { reason, .. } => DirectoryVerdict::NotAllowed { reason },
            },
            None => DirectoryVerdict::NotAllowed { reason: None },
        };
        DirectoryPeer {
            name: agent.name.clone(),
            display_name: agent.spec.display_name.clone(),
            profile: agent.spec.profile.as_str().to_owned(),
            verdict,
            roster_listing_superseded: agent.roster_listing_superseded,
        }
    }

    /// Fit the tool overrides a request writes at `field` to the agent they
    /// are for (`agent`: its profile, the launch's bound on agent memory for
    /// it, the set its record holds where the request does not move it, and
    /// whether it is placed on another host or bound to an external
    /// process), before the request is normalized:
    /// [`ToolOverridesRequest::fit`] on the profile's tool configuration as
    /// the mob's definition holds it and on what the host composes. An
    /// agent's request is left as it is: normalization refuses it at the
    /// member. A profile the mob lacks, or one bound to a realm profile,
    /// gives no configuration, and normalization refuses the first.
    fn fit_tool_overrides(
        mob: &MobHandle,
        requester: &ChangeRequester,
        agent: &FittedAgent<'_>,
        written: &mut Option<ToolOverridesRequest>,
        field: &str,
    ) -> Result<(), IdentityRefusal> {
        let Some(written) = written.as_mut() else {
            return Ok(());
        };
        if matches!(requester, ChangeRequester::Agent { .. }) {
            return Ok(());
        }
        let definition = mob.definition();
        written.fit_to(
            &ToolsFit {
                tools: profile_tools(definition, agent.profile),
                definition,
                memory_bound: agent.memory_bound,
                stored: agent.stored,
                held_tools: agent.held_tools,
                hosted: agent.hosted,
            },
            field,
        )
    }

    /// The tool units of the agent `read` names, or of a profile alone
    /// (the module `tools_read`). It reads the agent's row, the mob's
    /// definition and what the agent's member has mounted; it wakes no
    /// agent and writes nothing. An agent `requester` is not shown is
    /// answered as a name no agent holds, as every read of one agent.
    async fn tools(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        read: &ReadTools,
    ) -> Result<ToolsPage, IdentityRefusal> {
        let agent = match read.name.as_deref() {
            Some(name) => Some(self.tools_target(mob, requester, name).await?),
            None => None,
        };
        let profile = match (read.profile.as_deref(), &agent) {
            (Some(profile), _) => profile.to_owned(),
            (None, Some(agent)) => agent.spec.profile.as_str().to_owned(),
            (None, None) => {
                return Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                    problem: RequestProblem::Malformed,
                })
                .at("name")
                .with_detail(
                    "Name the agent whose tools to read (name), or the profile a new agent's \
                     tools are read on (profile).",
                ));
            }
        };
        let definition = mob.definition();
        let Some(binding) = definition
            .profiles
            .iter()
            .find_map(|(name, binding)| (name.as_str() == profile).then_some(binding))
        else {
            return Err(
                IdentityRefusal::new(IdentityRefusalKind::ProfileUnknown { profile }).at("profile"),
            );
        };
        let change = self
            .tools_change(mob, requester, agent.as_ref(), &profile)
            .await?;
        let overrides = agent.as_ref().map(|agent| row_tool_overrides(&agent.spec));
        let (mounted, seat) = match &agent {
            Some(agent) => {
                let (mounted, seat) = self.mounted(mob, &agent.name).await;
                (Some(mounted), seat)
            }
            None => (None, None),
        };
        let mut units = family_units(UnitFacts {
            // A profile bound by reference to a realm profile is not read
            // here: its switches, its locks and its gate are not known.
            profile: binding.as_inline().map(|profile| &profile.tools),
            definition,
            memory_bound: self.memory_bound(definition, &profile),
            overrides: overrides.as_ref(),
            mounted: mounted.as_ref(),
            live_profile: seat
                .as_ref()
                .and_then(|seat| definition.profiles.get(&seat.profile))
                .and_then(|binding| binding.as_inline())
                .map(|profile| &profile.tools),
        });
        // While the gate on tool choices is closed no unit takes a switch,
        // whoever asks.
        if self.tool_choice_gate.is_closed() {
            without_choices(&mut units);
        }
        let refused = match &change {
            ToolsChange::Refused(refusal) => Some(entry_reason(refusal)),
            ToolsChange::Allowed | ToolsChange::Held => None,
        };
        let mut page = ToolsPage {
            profile,
            spec_digest: agent.as_ref().map(|agent| agent.spec_digest.clone()),
            spec_revision: agent.as_ref().and_then(|agent| agent.revision),
            session_id: seat.and_then(|seat| seat.session_id),
            change,
            access_configured: true,
            removal: REMOVAL_NOT_SUPPORTED,
            units,
        };
        // Each tool's answer is the save's own: a caller who changes none
        // of these tools adds none and hands none back; a caller with a
        // view adds the tools its rules list, on the agent as its record
        // reads it (a new agent has no record: its profile alone).
        match (refused, &self.seen) {
            (Some(reason), _) => page.refuse_entries(reason),
            (None, Some(seen)) => {
                let no_labels = BTreeMap::new();
                let (name, labels) = agent.as_ref().map_or(("", &no_labels), |agent| {
                    (agent.name.as_str(), &agent.spec.labels)
                });
                let profile = page.profile.clone();
                page.bound_additions(|tool| seen.may_assign_tool(name, &profile, labels, tool));
            }
            (None, None) => {}
        }
        Ok(page)
    }

    /// Only a live observation carries a seat. Check the binding on both
    /// sides of the session read, which may wait behind a running turn.
    /// A revived member can reuse a session across generations.
    async fn mounted(
        &self,
        mob: &MobHandle,
        name: &str,
    ) -> (Mounted, Option<meerkat_mob::SeatedMember>) {
        let (Some(identities), Ok(identity), Some(member)) = (
            self.identities.upgrade(),
            AgentIdentity::parse(name),
            core_member_name(name),
        ) else {
            return (Mounted::None, None);
        };
        let binding = || {
            let IdentityEntryRead::Entry(view) = mob.identity_entry(&member).ok()? else {
                return None;
            };
            if readiness_of(mob, &view) != AgentReadiness::Live
                || view.rotation_in_flight.is_some()
                || view.host_preparation.is_some()
            {
                return None;
            }
            let EntryStanding::Seated(seat) = view.standing else {
                return None;
            };
            Some((mob.identity_life(&member).ok()?, seat))
        };
        let before = binding();
        let session = before
            .as_ref()
            .and_then(|(_, seat)| seat.session_id.as_ref());
        let Ok(mounted) = tokio::time::timeout(
            // The live catalog is optional evidence. A running turn can
            // hold its lock, while the saved choices remain editable.
            std::time::Duration::from_millis(250),
            identities.mounted_tools(&identity, session),
        )
        .await
        else {
            return (Mounted::None, None);
        };
        if matches!(mounted, Mounted::Live(_)) {
            if before != binding() {
                return (Mounted::None, None);
            }
            return (mounted, before.map(|(_, seat)| seat));
        }
        (mounted, None)
    }

    /// Whether `requester` may change the tool overrides of `agent`, or
    /// set them on a new agent of `profile` (`agent` is `None`), whatever
    /// the change stores: the first standing reason a change is refused
    /// for. An agent sets none; a caller whose view of the mob gives it no
    /// right on the agent's tools changes none of them (a new agent has no
    /// record to ask it of: a create is asked it of the agent it would
    /// make); an agent its host configures is changed there; a rule of
    /// the host's policy for a change of tools (`approval.tools`) must
    /// admit the requester (and a create must be admitted too, for a new
    /// agent); and the identity store's
    /// row must hold them. What one family's switch may be is answered per
    /// unit, and what the surface refuses before the family is asked is
    /// the surface's to add.
    ///
    /// While the launch's gate on tool choices is closed no change is
    /// taken, whatever the rules give the caller: `unsupported`
    /// ([`TOOL_CHOICES_NOT_TAKEN`]). It is said before the policy is
    /// asked, so a caller the rules would refuse, and a launch with no
    /// policy, is told this and not `change_denied`.
    async fn tools_change(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        agent: Option<&AgentFacts>,
        profile: &str,
    ) -> Result<ToolsChange, IdentityRefusal> {
        if matches!(requester, ChangeRequester::Agent { .. }) {
            return Ok(ToolsChange::Refused(ToolsChangeRefusal::unsupported(
                TOOL_OVERRIDES_BY_AN_AGENT,
            )));
        }
        if agent.is_some_and(|agent| !self.view_lets_change_tools(agent)) {
            return Ok(ToolsChange::Refused(ToolsChangeRefusal::access_denied()));
        }
        if agent.is_some_and(|agent| agent.configured) {
            return Ok(ToolsChange::Refused(ToolsChangeRefusal::of(
                IdentityRefusalKind::OwnerReadOnly.token(),
            )));
        }
        if agent.is_some_and(|agent| agent.spec.is_hosted()) {
            return Ok(ToolsChange::Refused(ToolsChangeRefusal::unsupported(
                TOOL_OVERRIDES_OF_A_PLACED_AGENT,
            )));
        }
        if self.tool_choice_gate.is_closed() {
            return Ok(ToolsChange::Refused(ToolsChangeRefusal::unsupported(
                TOOL_CHOICES_NOT_TAKEN,
            )));
        }
        let Some(policy) = self.policy.as_deref() else {
            return Ok(ToolsChange::Refused(ToolsChangeRefusal::change_denied()));
        };
        let facts = self.requester_facts(mob, policy, requester).await?;
        let labels = agent
            .map(|agent| agent.authority_labels(policy))
            .unwrap_or_default();
        let targets = [PlanTarget {
            identity: agent.map_or("", |agent| agent.name.as_str()),
            profile,
            authority_labels: &labels,
        }];
        // A change of the tools of an agent that exists touches no change
        // class: the rules for a change of tools alone are asked. A new
        // agent is a create too, and the stricter of the two is its answer.
        let planned = match agent {
            Some(_) => {
                plan_tools_approval(policy.approval(), &facts, &targets).map(|plan| plan.outcome)
            }
            None => {
                let classes = BTreeSet::from([ChangeClass::Create]);
                plan_approval_with_tools(
                    policy.approval(),
                    &facts,
                    &PlanRequest {
                        classes: &classes,
                        targets: &targets,
                        raise: false,
                        authority_field: None,
                    },
                    &targets,
                )
                .map(|(plan, _)| plan.outcome)
            }
        };
        let planned = match planned {
            Ok(planned) => planned,
            Err(refusal) => {
                let mut refused = ToolsChangeRefusal::of(refusal.kind_token());
                refused.change = match refusal.kind {
                    IdentityRefusalKind::ChangeDenied { change } => Some(change.token()),
                    IdentityRefusalKind::ToolsChangeDenied => Some(TOOLS_CHANGE_WORD),
                    _ => None,
                };
                return Ok(ToolsChange::Refused(refused));
            }
        };
        if !row_holds_tool_overrides() {
            return Ok(ToolsChange::Refused(ToolsChangeRefusal::unsupported(
                TOOL_OVERRIDES_NOT_STORED,
            )));
        }
        // The rules would hold the change for a person's decision: the
        // surface says what that is for its caller.
        if consent_of_outcome(&planned).is_none() {
            return Ok(ToolsChange::Held);
        }
        Ok(ToolsChange::Allowed)
    }

    /// The plan of `call`: the outcome its rules give it and the rendering
    /// a decider would be shown. Nothing is held and nothing is written. A
    /// change of an agent's tools alone touches no change class, and its
    /// plan is of its own type ([`IdentityReadAnswer::ToolsPlan`]).
    async fn plan(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        call: &IdentityChangeCall,
    ) -> Result<IdentityReadAnswer, IdentityRefusal> {
        // A launch without an identity policy plans no change.
        let Some(policy) = self.policy.as_deref() else {
            return Err(no_policy_for(&call.change));
        };
        // A plan is judged as its change is: where it asks the mob's record
        // of private members, the reads that record owes come first.
        self.owed_reads_awaited(mob, requester, Some(&call.change))
            .await;
        if self.is_private(mob, requester).await? {
            return Err(IdentityRefusal::new(IdentityRefusalKind::PrivateRequester));
        }
        if let Some(refusal) = requester.refused_by_its_session(mob).await {
            return Err(refusal);
        }
        let judged = self.judge(mob, policy, requester, call).await?;
        let request = judged.normalized.request();
        let adopts_or_creates = matches!(
            request.action,
            RequestAction::Adopt { .. } | RequestAction::Create { .. }
        );
        if judged.configured_target && !adopts_or_creates {
            return Err(IdentityRefusal::new(IdentityRefusalKind::OwnerReadOnly).at("name"));
        }
        if let Some(hooks) = &self.hooks {
            hooks.validate(request)?;
        }
        self.refuse_while_owning_mobs(mob, requester, &call.operation_id, request)
            .await?;
        // The plan of a change of tools that would be held, asked under a
        // person's right, is the refusal that change answers.
        if let Some(refusal) = not_held_under_a_right(call.tools_by_surface, &judged.normalized) {
            return Err(refusal);
        }
        // The plan of a create that would be held for a person, under a
        // taken name that its requester is shown, is the refusal that
        // create answers. A create the rules allow at once is planned as
        // it always was: its name is the commit's to refuse.
        if consent_of_outcome(judged.normalized.outcome()).is_none() && self.decisions.is_some() {
            self.refuse_shown_taken_names(mob, requester, &call.change)
                .await
                .map_err(|refusal| self.shown_refusal(requester, refusal))?;
        }
        let lines = |request: &IdentityRequest| match &self.hooks {
            Some(hooks) => hooks.consequences(request),
            None => Ok(Vec::new()),
        };
        // What a plan shows is what a decision of the request would hold,
        // so the digest it names is the one a decision binds.
        let rendering = match &self.decisions {
            Some(decisions) => decisions.render(mob, request).await?,
            None => render_v1(request, Some(&lines as &dyn ConsequenceHook))?,
        };
        let approver_id = match judged.normalized.outcome() {
            PlannedOutcome::Notify { approver_id }
            | PlannedOutcome::Review { approver_id, .. }
            | PlannedOutcome::RequireApproval { approver_id } => Some(approver_id.clone()),
            _ => None,
        };
        let request_digest = request.request_digest().map_err(|error| {
            IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                feature: format!("a request this build cannot digest: {error}"),
            })
        })?;
        // The schedules the change would take with it, as they are now.
        let schedules = match (&self.schedules, ScheduleEffect::of_action(&request.action)) {
            (Some(schedules), Some((effect, agent))) => Some(schedules_shown_to(
                &request.requester,
                schedules
                    .planned(mob.mob_id().as_str(), agent, effect)
                    .await,
            )),
            _ => None,
        };
        Ok(match &judged.normalized {
            NormalizedChange::Classes(normalized) => {
                IdentityReadAnswer::Plan(Box::new(ChangePlan {
                    outcome: normalized.plan.kind(),
                    change: normalized.plan.change,
                    approver_id,
                    timeout_ms: normalized.plan.timeout_ms,
                    request_digest,
                    subject_digest: rendering.subject_digest(),
                    rendering: rendering.into_string(),
                    roster_listing_superseded: judged.roster_listing_superseded,
                    schedules,
                    tools_outcome: normalized.tools_outcome,
                }))
            }
            NormalizedChange::ToolsAlone(normalized) => {
                let plan: &ToolsApprovalPlan = &normalized.plan;
                IdentityReadAnswer::ToolsPlan(Box::new(ToolsChangePlan::new(
                    plan.kind(),
                    approver_id,
                    plan.timeout_ms,
                    request_digest,
                    rendering.subject_digest(),
                    rendering.into_string(),
                    judged.roster_listing_superseded,
                )))
            }
        })
    }
}

#[async_trait]
impl IdentityFamily for IdentityGate {
    async fn change(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        call: IdentityChangeCall,
    ) -> IdentityOutcome {
        let outcome = match self.changed(mob, requester, &call).await {
            Ok(outcome) => outcome,
            Err(refusal) => IdentityOutcome::Refused(refusal),
        };
        self.shown_outcome(requester, outcome)
    }

    async fn withdraw(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: WithdrawRequest,
    ) -> Result<Withdrawn, IdentityRefusal> {
        if self.policy.is_none() {
            return Err(no_policy(IdentityRefusalKind::ChangeDenied {
                change: ChangeClass::Create,
            }));
        }
        // A withdrawal is admitted as a change is: a member private to a
        // person asks for none, and a call attributed to another agent
        // than its session's member withdraws nothing of that agent's.
        // An agent's is judged by the mob's record of private members: the
        // reads that record owes come first.
        self.owed_reads_awaited(mob, requester, None).await;
        if self.is_private(mob, requester).await? {
            return Err(IdentityRefusal::new(IdentityRefusalKind::PrivateRequester));
        }
        if let Some(refusal) = requester.refused_by_its_session(mob).await {
            return Err(refusal);
        }
        // Of the host only its operator withdraws another requester's
        // change. A host surface that is not the operator (a Console caller
        // that is no verified person) is neither the requester nor the
        // host, whatever surface the call came through.
        if matches!(
            requester,
            ChangeRequester::Host {
                operator: false,
                ..
            }
        ) {
            return Err(
                IdentityRefusal::new(IdentityRefusalKind::DecisionNotFound).with_detail(
                    "A held change is withdrawn by the requester that asked for it, or by the \
                     host's operator: this caller is neither, and nothing was withdrawn.",
                ),
            );
        }
        // A requester that is not the host's operator withdraws its own
        // change, and is told nothing of another requester's: named by an
        // operation id that is not its own, a change answers what an
        // operation no decision holds answers. This is asked here, before
        // the holder looks the decision up, so that nothing of it is read:
        // the decision itself tells a withdrawer that is not its requester
        // apart only while it is open, and one that has ended would say how
        // it ended. Whatever surface the call came through asks no less.
        if !matches!(requester, ChangeRequester::Host { operator: true, .. })
            && !request.operation_id.is_of(&requester.recorded())
        {
            return Err(IdentityRefusal::new(IdentityRefusalKind::DecisionNotFound));
        }
        match &self.decisions {
            Some(decisions) => decisions.withdraw(mob, requester, &request),
            None => Err(IdentityRefusal::new(IdentityRefusalKind::DecisionNotFound)),
        }
    }

    async fn changes_hold(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: ChangesHoldRequest,
    ) -> Result<ChangesHold, IdentityRefusal> {
        if self.policy.is_none() {
            return Err(no_policy(IdentityRefusalKind::ChangeDenied {
                change: ChangeClass::Create,
            }));
        }
        // The hold is the host's: its operator's, or a verified person's
        // whom the host's surface admitted to it (the Console asks
        // `runtime.admin` first). An agent holds nothing, and neither does a
        // caller its surface could not verify.
        if !matches!(
            requester,
            ChangeRequester::Host { operator: true, .. } | ChangeRequester::Human { .. }
        ) {
            return Err(IdentityRefusal::new(IdentityRefusalKind::ChangeDenied {
                change: ChangeClass::Create,
            })
            .with_detail(
                "Only the host's operator, or a signed-in person the host admits to it, holds \
                 or releases the mob's changes of agents: nothing was changed.",
            ));
        }
        mob.set_identity_changes_held(request.held)
            .await
            .map_err(read_failed)?;
        if let Some(reason) = request.reason.as_deref() {
            tracing::info!(
                held = request.held,
                reason,
                "the host set the hold of the mob's changes of agents"
            );
        }
        Ok(ChangesHold::new(request.held))
    }

    async fn settle_preparation(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        call: SettlePreparationCall,
    ) -> IdentityOutcome {
        match self.settled(mob, requester, &call).await {
            Ok(outcome) => outcome,
            Err(refusal) => IdentityOutcome::Refused(refusal),
        }
    }

    async fn get_with_model(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: GetAgent,
    ) -> Result<super::AgentWithModel, IdentityRefusal> {
        self.owed_reads_awaited(mob, requester, None).await;
        let agent = self.target(mob, requester, &request.name).await?;
        let held = self.held_operations(mob, requester)?;
        let model_override = agent
            .spec
            .model_override()
            .map(|id| super::AgentModelChoice::try_from(id.to_owned()))
            .transpose()
            .map_err(|error| read_failed(MobError::Internal(error.to_owned())))?;
        // Creation and editing can have different rights. Ask the capability
        // rules for this exact agent and expose only the host's compatible
        // offers. Absence is distinct from support with an empty offer list.
        let name = agent.spec.profile.as_str();
        let offered = if !agent.configured
            && !agent.archived
            && agent.spec.binding.is_none()
            && agent.spec.backend.is_none()
            && mob.supports_identity_model_update(&agent.spec, None)
            && self.models.config.is_some()
            && let Some(policy) = self.policy.as_deref()
            && !matches!(requester, ChangeRequester::Agent { .. })
        {
            let facts = self.requester_facts(mob, policy, requester).await?;
            let target = PlanTarget {
                identity: &agent.name,
                profile: name,
                authority_labels: &agent.authority_labels(policy),
            };
            let plan = plan_approval(
                policy.approval(),
                &facts,
                &PlanRequest {
                    classes: &BTreeSet::from([ChangeClass::Capability]),
                    targets: &[target],
                    raise: false,
                    authority_field: None,
                },
            );
            plan.ok().map(|_| policy.model_choices(name))
        } else {
            None
        };
        let mut choices = self
            .models
            .on(mob)
            .choices(name, offered.unwrap_or_default())
            .await;
        choices.model_choices.retain(|choice| {
            mob.supports_identity_model_update(&agent.spec, Some(choice.as_str()))
        });
        let model = model_override
            .as_ref()
            .map(|choice| choice.as_str().to_owned())
            .or_else(|| choices.model.clone());
        Ok(super::AgentWithModel {
            record: Box::new(
                self.shown_record(mob, requester, agent.record(), &held)
                    .await,
            ),
            selection: Some(super::AgentModelSelection {
                model,
                profile_model: choices.model,
                model_choices: offered.map(|_| choices.model_choices),
                model_override,
            }),
        })
    }

    async fn directory_with_models(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        request: ReadDirectory,
    ) -> Result<super::DirectoryWithModels, IdentityRefusal> {
        self.owed_reads_awaited(mob, requester, None).await;
        let mut page =
            super::DirectoryWithModels::from(self.directory(mob, requester, &request).await?);
        let models = self.models.on(mob);
        for profile in &mut page.profiles {
            let name = &profile.entry.profile;
            let offered = match (&self.policy, &profile.entry.verdict) {
                (_, DirectoryVerdict::NotAllowed { .. }) | (None, _) => &[][..],
                (Some(policy), _) => policy.model_choices(name),
            };
            profile.models = Some(models.choices(name, offered).await);
        }
        Ok(page)
    }

    async fn read(
        &self,
        mob: &MobHandle,
        requester: &ChangeRequester,
        read: IdentityRead,
    ) -> Result<IdentityReadAnswer, IdentityRefusal> {
        // An agent is shown no agent that is private to a person
        // ([`Self::sees`]): its list, get, directory and read of an agent's
        // tools ask the mob's record of private members, so the reads that
        // record owes come first. A plan waits for them itself, and no
        // other read asks the record.
        match &read {
            IdentityRead::List(_)
            | IdentityRead::Get(_)
            | IdentityRead::Directory(_)
            | IdentityRead::Tools(_) => {
                self.owed_reads_awaited(mob, requester, None).await;
            }
            IdentityRead::Operation(_) | IdentityRead::Plan(_) => {}
        }
        match read {
            IdentityRead::List(list) => Ok(IdentityReadAnswer::List(
                self.list(mob, requester, &list).await?,
            )),
            IdentityRead::Get(GetAgent { name, .. }) => {
                let agent = self.target(mob, requester, &name).await?;
                let held = self.held_operations(mob, requester)?;
                Ok(IdentityReadAnswer::Get(Box::new(
                    self.shown_record(mob, requester, agent.record(), &held)
                        .await,
                )))
            }
            IdentityRead::Operation(operation_id) => {
                // An agent reads its own operations only: another
                // requester's reads to it as one nobody asked. The host and
                // a person read what their surface admits them to.
                if matches!(requester, ChangeRequester::Agent { .. })
                    && !operation_id.is_of(&requester.recorded())
                {
                    return Ok(IdentityReadAnswer::Operation(OperationState::Unknown));
                }
                let state = match committed_outcome(mob, &operation_id).await {
                    Ok(Some(outcome)) => OperationState::Outcome(outcome),
                    // No change committed under it: a decision may hold it.
                    Ok(None) => match &self.decisions {
                        Some(decisions) => match decisions.held(mob, &operation_id).await? {
                            Some(outcome) => OperationState::Outcome(outcome),
                            None => OperationState::Unknown,
                        },
                        None => OperationState::Unknown,
                    },
                    Err(error) => return Err(unsettled(&operation_id, &error)),
                };
                Ok(IdentityReadAnswer::Operation(state))
            }
            IdentityRead::Directory(directory) => Ok(IdentityReadAnswer::Directory(
                self.directory(mob, requester, &directory).await?,
            )),
            IdentityRead::Plan(call) => self.plan(mob, requester, &call).await,
            IdentityRead::Tools(tools) => Ok(IdentityReadAnswer::Tools(Box::new(
                self.tools(mob, requester, &tools).await?,
            ))),
        }
    }
}

/// What a launch gives beside its identity policy when it attaches the
/// family ([`crate::UnifiedRuntime::attach_identity_policy`]).
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct IdentityFamilyOptions {
    /// The host's own check of each request, and its consequence lines.
    pub hooks: Option<Arc<dyn IdentityHostHooks>>,
    /// What follows an update of an agent's instructions and a removal, in
    /// place of the launch's own step. Without it the identity runtime's
    /// step follows them: it records the changed instructions for the
    /// agent, answers when they apply, and revokes a removed agent's
    /// record.
    pub instruction_step: Option<Arc<dyn InstructionStep>>,
    /// Where the notice of a decision that ended goes: without it no
    /// requester is told, and each reads its operation's state.
    pub decision_notices: Option<Arc<dyn IdentityDecisionNotices>>,
    /// The realm's profiles, which a profile of the mob may be bound to by
    /// reference: the store the members' builds resolve them from. A held
    /// change of an agent on such a profile shows what the realm profile
    /// declares; without the store it is refused `unsupported`.
    pub realm_profiles: Option<Arc<dyn meerkat_mob::RealmProfileStore>>,
    /// The launch's schedules, which follow an agent's archive, unarchive
    /// and removal. Without them a change of an agent changes no schedule,
    /// and its answers and plans say nothing of schedules.
    pub schedules: Option<Arc<dyn AgentSchedules>>,
    /// The gate on tool choices the launch's family and its executor work
    /// under ([`meerkat_mob::IdentityToolChoiceGate`]): closed, as these
    /// options are made, and for every launch that hands in no other. The
    /// gateway's launch hands in the whole gate
    /// ([`Self::with_tool_choice_gate`]), the one production line of this
    /// crate that opens it for a launch; the family then judges each
    /// request by its caller, and the executor hands Core each write under
    /// a gate no wider than that write needs. While it is
    /// closed no request
    /// gives an agent a tool choice of its own, changes the one its record
    /// holds or takes it back, and the read of an agent's tools says so.
    pub tool_choice_gate: meerkat_mob::IdentityToolChoiceGate,
}

impl IdentityFamilyOptions {
    /// Nothing beside the policy.
    pub fn new() -> Self {
        Self::default()
    }

    /// These options, with the host's hooks `hooks`.
    #[must_use]
    pub fn with_host_hooks(mut self, hooks: Arc<dyn IdentityHostHooks>) -> Self {
        self.hooks = Some(hooks);
        self
    }

    /// These options, with `step` after an update of an agent's
    /// instructions and after a removal.
    #[must_use]
    pub fn with_instruction_step(mut self, step: Arc<dyn InstructionStep>) -> Self {
        self.instruction_step = Some(step);
        self
    }

    /// These options, telling the requester of a decision that ended
    /// through `notices`.
    #[must_use]
    pub fn with_decision_notices(mut self, notices: Arc<dyn IdentityDecisionNotices>) -> Self {
        self.decision_notices = Some(notices);
        self
    }

    /// These options, with the launch's schedules `schedules`: the
    /// schedules that target an agent are paused by its archive, resumed by
    /// its unarchive and ended by its removal. The answers then carry the
    /// list of those schedules: see [`SchedulesFollowed`] for who is given
    /// it and what a host that serves other callers withholds itself.
    #[must_use]
    pub fn with_schedules(mut self, schedules: Arc<dyn AgentSchedules>) -> Self {
        self.schedules = Some(schedules);
        self
    }

    /// These options, reading the realm's profiles from `realm_profiles`.
    #[must_use]
    pub fn with_realm_profiles(
        mut self,
        realm_profiles: Arc<dyn meerkat_mob::RealmProfileStore>,
    ) -> Self {
        self.realm_profiles = Some(realm_profiles);
        self
    }

    /// These options, under the gate on tool choices `gate`
    /// ([`Self::tool_choice_gate`]).
    #[must_use]
    pub fn with_tool_choice_gate(mut self, gate: meerkat_mob::IdentityToolChoiceGate) -> Self {
        self.tool_choice_gate = gate;
        self
    }
}

impl std::fmt::Debug for IdentityFamilyOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IdentityFamilyOptions")
            .field("hooks", &self.hooks.is_some())
            .field("instruction_step", &self.instruction_step.is_some())
            .field("decision_notices", &self.decision_notices.is_some())
            .field("realm_profiles", &self.realm_profiles.is_some())
            .field("schedules", &self.schedules.is_some())
            .field("tool_choice_gate", &self.tool_choice_gate)
            .finish()
    }
}

/// What the seam asks the launch about its agents: the spec the identity
/// runtime serves an agent under, and the policy's authority fields.
struct GateSpecs {
    policy: Option<Arc<IdentityCreationPolicy>>,
    /// A back-edge, as the gate's own.
    identities: Weak<IdentityRuntime>,
    /// The launch's explicit answers on agent memory, per profile.
    agent_memory_profiles: Arc<std::collections::BTreeMap<meerkat_mob::ProfileName, bool>>,
}

/// Whether the launch's answer on agent memory for `profile` of the mob of
/// `definition` is a bound, under the launch's explicit answers
/// `profiles`: the one rule the build customizer reads
/// ([`crate::identity_first::agent_memory::profile_memory_answer`]).
fn memory_bound_for(
    profiles: &std::collections::BTreeMap<meerkat_mob::ProfileName, bool>,
    definition: &meerkat_mob::MobDefinition,
    profile: &str,
) -> bool {
    use crate::identity_first::agent_memory::{ProfileMemoryAnswer, profile_memory_answer};
    profile_memory_answer(
        definition,
        &meerkat_mob::ProfileName::from(profile),
        profiles,
    ) == ProfileMemoryAnswer::Bound
}

#[async_trait]
impl AgentSpecs for GateSpecs {
    async fn configured_spec(&self, _mob: &MobHandle, name: &str) -> Option<DurableAgentSpec> {
        let identity = AgentIdentity::parse(name).ok()?;
        let identities = self.identities.upgrade()?;
        let registered = identities.registered_spec(&identity).await.ok()?;
        Some(registered.spec)
    }

    fn is_authority_field(&self, key: &str) -> bool {
        self.policy
            .as_deref()
            .is_some_and(|policy| policy.authority_field(key).is_some())
    }

    fn memory_bound(&self, definition: &meerkat_mob::MobDefinition, profile: &str) -> bool {
        memory_bound_for(&self.agent_memory_profiles, definition, profile)
    }
}

/// The launch's executor: Core's change path, under the preparation the
/// launch's policy names for each profile, and after each change that
/// committed, the identity runtime's registration of each agent it wrote
/// and the launch's schedules following the agent it stopped, brought back
/// or removed. It is the one place these are asked from, whoever commits:
/// the gate at once, or the decisions' driver after a person approved. So a
/// create a person approved is prepared exactly as one the rules allow at
/// once.
///
/// It is also the one place that tells the identity runtime to forget what
/// it read of the record of each agent a change names
/// ([`IdentityRuntime::forget_unseated_record`]): however the attempt ends
/// (an outcome, an error that may have committed, a caller that stopped
/// waiting), so a record read before a change is never decided on after it.
#[derive(Clone)]
struct LaunchExecutor {
    core: CoreChangeExecutor,
    /// The launch's identity policy, whose `preparation` says how the host
    /// prepares an agent of each profile before its first use.
    policy: Option<Arc<IdentityCreationPolicy>>,
    /// A back-edge, as the gate's own.
    identities: Weak<IdentityRuntime>,
    /// The launch's schedules, when it gives the family any.
    schedules: Option<Arc<dyn AgentSchedules>>,
}

/// Forgets, when it is dropped, what the identity runtime read of the
/// records of the agents `names`.
struct ForgetRecordsRead {
    identities: Weak<IdentityRuntime>,
    names: Vec<String>,
}

impl Drop for ForgetRecordsRead {
    fn drop(&mut self) {
        if let Some(identities) = self.identities.upgrade() {
            for name in &self.names {
                identities.forget_unseated_record(name);
            }
        }
    }
}

#[async_trait]
impl IdentityChangeExecutor for LaunchExecutor {
    async fn commit(&self, commit: ChangeCommit<'_>) -> Result<ChangeCommitted, ExecutorError> {
        let (mob, request) = (commit.mob, commit.request);
        let forget = ForgetRecordsRead {
            identities: Weak::clone(&self.identities),
            names: request
                .action
                .identities()
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };
        // A commit that names no preparation gets the launch's: every
        // create of the launch commits an agent of a prepared profile
        // pending its preparation.
        let commit = match (self.policy.as_deref(), commit.preparations) {
            (Some(policy), None) => commit.with_preparations(policy.preparations()),
            _ => commit,
        };
        let committed = self.core.commit(commit).await;
        // Core answered: whatever it answered, the records the change names
        // are read again from here on. A caller that stops waiting before
        // this line drops the guard, which forgets them the same.
        drop(forget);
        let mut committed = committed?;
        // Each agent the change wrote is served from its record from now
        // on: registered, registered again or forgotten, with no wake.
        if let Some(identities) = self.identities.upgrade() {
            for agent in committed.outcome.agents() {
                identities.note_agent_record_changed(&agent.name).await;
            }
        }
        // The schedules that target an agent this change archived,
        // unarchived or removed follow it, and its answer says which. A
        // change Core answers from its receipt committed before: the family
        // has its schedules follow it again where the agent still stands
        // by it.
        if let Some(schedules) = &self.schedules
            && !committed.replayed
            && !committed.outcome.agents().is_empty()
            && let Some((effect, agent)) = ScheduleEffect::of_action(&request.action)
        {
            let followed = schedules.follow(mob.mob_id().as_str(), agent, effect).await;
            committed.outcome = committed
                .outcome
                .with_schedules(agent, schedules_shown_to(&request.requester, followed));
        }
        Ok(committed)
    }

    async fn settle_preparation(
        &self,
        settle: PreparationSettle<'_>,
    ) -> Result<ChangeCommitted, ExecutorError> {
        let committed = self.core.settle_preparation(settle).await?;
        // The settled agent has a member now: it is served from its record,
        // registered with no wake.
        if let Some(identities) = self.identities.upgrade() {
            for agent in committed.outcome.agents() {
                identities.note_agent_record_changed(&agent.name).await;
            }
        }
        Ok(committed)
    }
}

/// What `requester` is answered about an agent's schedules: an agent that
/// asks for a change is told what became of them and how many they are,
/// and is not given their list (a schedule that targets an agent may be
/// anybody's). A surface whose caller is no agent scopes the list itself,
/// by what it knows of its caller.
fn schedules_shown_to(requester: &Requester, followed: SchedulesFollowed) -> SchedulesFollowed {
    if requester.kind() == RequesterKind::Agent {
        followed.without_list()
    } else {
        followed
    }
}

/// The mobs an agent's session owns, read where their owners are recorded,
/// for every mob the launch's agent mob tools know, loaded or not: the
/// owner record of each mob whose actor runs, the owner of each mob held
/// before activation, and the owner record in the store of each mob that
/// is not loaded. No mob is loaded for the question, and nothing is kept
/// here.
struct HostedOwnedMobs(Arc<meerkat_mob_mcp::MobMcpState>);

#[async_trait]
impl OwnedMobs for HostedOwnedMobs {
    async fn ending_with_archive_of(
        &self,
        session: &meerkat_core::SessionId,
    ) -> Result<Vec<meerkat_mob::MobId>, MobError> {
        let read = self.read_ending_with_archive_of(session).await?;
        // A mob whose owner could not be read may be the session's: this
        // method has no answer that says so, and never answers a list that
        // leaves such a mob out.
        if !read.not_known.is_empty() {
            return Err(MobError::Internal(format!(
                "the owner of {} mob(s) the launch knows could not be read",
                read.not_known.len()
            )));
        }
        // A quarantined mob of the session's ends with its archive as the
        // others do: this method answers every such mob.
        let mut owned = read.ending_with_archive;
        owned.extend(read.quarantined.into_iter().map(|own| own.mob));
        Ok(owned)
    }

    async fn read_ending_with_archive_of(
        &self,
        session: &meerkat_core::SessionId,
    ) -> Result<super::executor::OwnedMobsRead, MobError> {
        use super::executor::{OwnedMobNotKnown, OwnedMobNotKnownCause, OwnedMobQuarantined};
        // One read of every mob the mob tools know. It fails, and never
        // answers an empty list, when the restore of the persisted mobs
        // failed. A mob that is not loaded is read from its store and stays
        // not loaded; a mob held before activation ends with its owner's
        // archive as a hosted one does.
        let read = self.0.mobs_owned_by_bridge_session(session).await?;
        // The mob's own record says whether it still ends with its owner's
        // archive (a mob its host kept past that archive does not), and
        // whether it is the mob the owner's delegated helpers run in, which
        // the owner cannot destroy. A mob whose store is quarantined is told
        // apart, with the class of its quarantine: the seam decides by the
        // class whether the agent's own destroy reaches the mob.
        // The same exemptions apply while the create holds the id. Only
        // after publication can the agent be asked to destroy the mob.
        let blocks_archive = |destroys: bool, implicit: bool| destroys && !implicit;
        let mut ending_with_archive = Vec::new();
        let mut quarantined = Vec::new();
        for owned in read.owned {
            if !blocks_archive(
                owned.destroys_at_owner_archive(),
                owned.owner.implicit_delegation_mob,
            ) {
                continue;
            }
            match owned.quarantined {
                None => ending_with_archive.push(owned.mob_id),
                Some(class) => quarantined.push(OwnedMobQuarantined::new(owned.mob_id, class)),
            }
        }
        let not_known = read
            .not_known
            .into_iter()
            .filter_map(|unread| {
                use meerkat_mob_mcp::OwnerNotKnownCause;
                let cause = match unread.cause {
                    OwnerNotKnownCause::Creating {
                        destroys_at_owner_archive,
                        implicit_delegation_mob,
                    } => {
                        if !blocks_archive(destroys_at_owner_archive, implicit_delegation_mob) {
                            return None;
                        }
                        OwnedMobNotKnownCause::Creating
                    }
                    OwnerNotKnownCause::Quarantined { class } => {
                        OwnedMobNotKnownCause::Quarantined { class }
                    }
                    OwnerNotKnownCause::ForeignSchema => OwnedMobNotKnownCause::ForeignSchema,
                    _ => OwnedMobNotKnownCause::ReadFailed,
                };
                Some(OwnedMobNotKnown::new(unread.mob_id, cause))
            })
            .collect();
        Ok(
            super::executor::OwnedMobsRead::new(ending_with_archive, not_known)
                .with_quarantined(quarantined),
        )
    }
}

/// The executor a launch's family commits through, and every holder of a
/// decision's permit commits through too: Core's change path, with what the
/// seam asks of the launch wired once, here.
fn change_executor(
    policy: Option<&Arc<IdentityCreationPolicy>>,
    identities: &Arc<IdentityRuntime>,
    instruction_step: Option<Arc<dyn InstructionStep>>,
    schedules: Option<Arc<dyn AgentSchedules>>,
    owned_mobs: Option<Arc<dyn OwnedMobs>>,
    agent_memory_profiles: &Arc<std::collections::BTreeMap<meerkat_mob::ProfileName, bool>>,
    tool_choice_gate: meerkat_mob::IdentityToolChoiceGate,
) -> Arc<LaunchExecutor> {
    let core = CoreChangeExecutor::new()
        .with_agent_specs(Arc::new(GateSpecs {
            policy: policy.cloned(),
            identities: Arc::downgrade(identities),
            agent_memory_profiles: Arc::clone(agent_memory_profiles),
        }))
        .with_tool_choice_gate(tool_choice_gate);
    let core = match owned_mobs {
        Some(owned) => core.with_owned_mobs(owned),
        None => core,
    };
    // What follows an update of an agent's instructions and a removal: the
    // step the launch's host gave, else the identity runtime's own, which
    // records the changed text for the agent and revokes a removed agent's
    // record.
    let step = instruction_step.unwrap_or_else(|| identities.instruction_step());
    Arc::new(LaunchExecutor {
        core: core.with_instruction_step(step),
        policy: policy.cloned(),
        identities: Arc::downgrade(identities),
        schedules,
    })
}

/// The executor a decided change is carried out through: the launch's
/// executor, behind the policy the launch has when the change is carried
/// out. A person's approval is evidence, never authority over that policy:
/// a change its rules deny now is refused `change_denied`, and the launch's
/// executor is not asked.
struct DecidedExecutor {
    /// The launch's rules and reads: a copy of the gate that holds no
    /// decisions.
    rules: IdentityGate,
    launch: Arc<dyn IdentityChangeExecutor>,
}

#[async_trait]
impl IdentityChangeExecutor for DecidedExecutor {
    async fn commit(&self, commit: ChangeCommit<'_>) -> Result<ChangeCommitted, ExecutorError> {
        if let Some(refusal) = self
            .rules
            .denied_now(commit.mob, commit.requester, commit.request)
            .await
        {
            return Ok(ChangeCommitted::refused(refusal));
        }
        self.launch.commit(commit).await
    }
}

/// What the holder of decisions reads through: the mob the identity
/// runtime serves, an agent as the gate reads it, and a realm profile as
/// the realm's own store holds it.
struct HeldReads {
    rules: IdentityGate,
    /// The realm's profiles, which a profile of the mob may be bound to by
    /// reference: the store the members' builds resolve them from.
    realm_profiles: Option<Arc<dyn meerkat_mob::RealmProfileStore>>,
}

#[async_trait]
impl HeldChangeHost for HeldReads {
    fn mob(&self, mob_id: &str) -> Option<MobHandle> {
        self.rules
            .identities
            .upgrade()?
            .family_mob_handle()
            .filter(|mob| mob.mob_id().as_str() == mob_id)
    }

    async fn target(
        &self,
        mob: &MobHandle,
        identity: &str,
    ) -> Result<Option<HeldTarget>, IdentityRefusal> {
        let Some(policy) = self.rules.policy.as_deref() else {
            return Ok(None);
        };
        Ok(self
            .rules
            .agent(mob, identity)
            .await?
            .map(|agent| HeldTarget::new(agent.entry(policy), agent.configured)))
    }

    async fn realm_profile(
        &self,
        _mob: &MobHandle,
        name: &str,
    ) -> Result<Option<meerkat_mob::Profile>, IdentityRefusal> {
        // Without the realm's store, and for a profile it cannot read now,
        // nobody can show the profile: the holder refuses the change.
        let Some(realm_profiles) = &self.realm_profiles else {
            return Ok(None);
        };
        match realm_profiles.get(name).await {
            Ok(stored) => Ok(stored.map(|stored| stored.profile)),
            Err(error) => {
                tracing::warn!(
                    realm_profile = name,
                    %error,
                    "a realm profile could not be read for a held change of agents"
                );
                Ok(None)
            }
        }
    }
}

/// What a launch says once for the families of the mobs it hosts beside
/// its launch mob: its identity policy, what it gave beside it
/// ([`crate::UnifiedRuntime::attach_identity_policy`]), and the host's one
/// store of durable decisions, in which every mob's changes a person
/// decides are held. One policy holds for every mob of the launch.
#[derive(Clone)]
pub(crate) struct LaunchIdentityPolicy {
    pub(crate) policy: Arc<IdentityCreationPolicy>,
    pub(crate) options: IdentityFamilyOptions,
    pub(crate) decisions: crate::durable_decisions::RuntimeDecisions,
}

/// The holder of the changes of `mob`'s agents that a person decides, over
/// the host's decisions `decisions`: it reads through a copy of `gate`
/// that holds no decisions (so nothing here holds itself), commits through
/// `executor` behind the rules the launch has when a change is carried
/// out, and is given the launch's source of consequence lines and its
/// notice route. It starts nothing.
fn held_changes(
    mob: &crate::mob_handle_runtime::MobRuntime,
    gate: &IdentityGate,
    executor: Arc<dyn IdentityChangeExecutor>,
    options: &IdentityFamilyOptions,
    decisions: &crate::durable_decisions::RuntimeDecisions,
) -> IdentityDecisions {
    let held: Arc<dyn HeldChangeHost> = Arc::new(HeldReads {
        rules: gate.clone(),
        realm_profiles: options.realm_profiles.clone().or_else(|| {
            mob.agent_mob_mcp_state()
                .and_then(|state| state.realm_profile_store().cloned())
        }),
    });
    let decided: Arc<dyn IdentityChangeExecutor> = Arc::new(DecidedExecutor {
        rules: gate.clone(),
        launch: executor,
    });
    let mut holder = IdentityDecisions::new(decisions, decided, held);
    if let Some(hooks) = options.hooks.clone() {
        holder =
            holder.with_consequences(host_consequences_of(move |request: &IdentityRequest| {
                hooks.consequences(request)
            }));
    }
    if let Some(notices) = options.decision_notices.clone() {
        holder = holder.with_notices(notices);
    }
    holder
}

/// The held changes a host keeps under a mob's id, as a release a create
/// asks ([`crate::private_owners::PrivateOwners::bind_create_release`]):
/// the changes still held for a person's decision whose body names the id
/// were asked for an earlier mob of it, and are withdrawn as the host
/// before the new mob exists.
struct HeldChangesOfAnEarlierMob(crate::durable_decisions::RuntimeDecisions);

#[async_trait]
impl crate::private_owners::MobCreateRelease for HeldChangesOfAnEarlierMob {
    fn what(&self) -> &'static str {
        "the held changes of the mob's agents"
    }

    async fn release_before_create(&self, mob_id: &meerkat_mob::MobId) -> Result<(), String> {
        let withdrawn = super::decided::withdraw_open_held_changes_of(&self.0, mob_id.as_str())?;
        if withdrawn > 0 {
            tracing::info!(
                %mob_id,
                withdrawn,
                "held changes of an earlier mob of the id were withdrawn before a create"
            );
        }
        Ok(())
    }
}

/// The gate of the family of the mob `mob` wraps, over that mob's own
/// identity runtime `identities`, and the executor it commits through.
/// Everything it judges by is that mob's: its wrapper's record of private
/// members (the launch's one record, keyed by mob), whether its runtime is
/// governed, and the mobs its agents' sessions own. The gate holds no
/// change a person decides: its caller adds the holder where the mob has
/// one.
fn family_gate(
    mob: &crate::mob_handle_runtime::MobRuntime,
    identities: &Arc<IdentityRuntime>,
    policy: Option<Arc<IdentityCreationPolicy>>,
    options: &IdentityFamilyOptions,
) -> (IdentityGate, Arc<dyn IdentityChangeExecutor>) {
    // The mobs an agent's session owns are recorded by the launch's
    // agent mob tools: a launch without them has no agent that creates
    // a mob, and refuses no archive or removal for one.
    let owned_mobs: Option<Arc<dyn OwnedMobs>> = mob
        .agent_mob_mcp_state()
        .map(|state| Arc::new(HostedOwnedMobs(state)) as Arc<dyn OwnedMobs>);
    let executor = change_executor(
        policy.as_ref(),
        identities,
        options.instruction_step.clone(),
        options.schedules.clone(),
        owned_mobs.clone(),
        mob.agent_memory_profiles(),
        options.tool_choice_gate,
    );
    let mut gate = IdentityGate::new(policy, identities, Arc::clone(&executor))
        .with_tool_choice_gate(options.tool_choice_gate)
        .with_private_members(Arc::new(mob.private_owners().clone()))
        .with_agent_memory_profiles(Arc::clone(mob.agent_memory_profiles()))
        .on_governed_runtime(mob.native_work_governed());
    gate.models = super::model_choice::MemberModels {
        config: mob.member_model_config(),
        realm_profiles: options.realm_profiles.clone().or_else(|| {
            mob.agent_mob_mcp_state()
                .and_then(|state| state.realm_profile_store().cloned())
        }),
    };
    if let Some(owned) = owned_mobs {
        gate = gate.with_owned_mobs(owned);
    }
    if let Some(hooks) = options.hooks.clone() {
        gate = gate.with_host_hooks(hooks);
    }
    if let Some(schedules) = options.schedules.clone() {
        gate = gate.with_schedules(schedules);
    }
    (gate, executor)
}

/// Attach the family of a mob a host serves beside its launch mob to that
/// mob's own identity runtime `identities`, over that mob's wrapper `mob`:
/// its reads, and under `launch` (the launch's one identity policy) its
/// changes. Without `launch` every change is refused, as for the launch mob
/// of a launch without a policy. It builds one value: nothing is read and
/// nothing is started.
///
/// A change of such a mob that a person decides is held in the host's one
/// store of durable decisions, filed under the mob's incarnation
/// ([`IdentityDecisions::filed_by_incarnation`]). This family starts no
/// driver: the launch's one driver carries an approved change out through
/// this mob's own holder
/// ([`super::decided::HeldChangeFamilies`]).
///
/// The policy is applied as a mob beside the launch mob applies it
/// ([`IdentityCreationPolicy::for_a_mob_beside_the_launch_mob`]): a rule
/// that names agents only tightens here, since the launch's rules by name
/// were written with the launch mob's agents in mind, and for none of this
/// mob's.
pub(crate) fn attach_host_mob_family(
    mob: &crate::mob_handle_runtime::MobRuntime,
    identities: &Arc<IdentityRuntime>,
    launch: Option<&LaunchIdentityPolicy>,
) {
    let no_options = IdentityFamilyOptions::new();
    let (policy, options) = match launch {
        Some(launch) => (
            Some(Arc::new(launch.policy.for_a_mob_beside_the_launch_mob())),
            &launch.options,
        ),
        None => (None, &no_options),
    };
    let changes_enabled = policy.is_some();
    let (mut gate, executor) = family_gate(mob, identities, policy, options);
    if let Some(launch) = launch {
        let holder =
            held_changes(mob, &gate, executor, options, &launch.decisions).filed_by_incarnation();
        gate = gate.with_decisions(holder, None, launch.decisions.owner().clone());
    }
    identities.attach_identity_gate(Arc::new(gate), changes_enabled);
}

impl crate::UnifiedRuntime {
    /// Attach this launch's identity policy: from now on the runtime serves
    /// the changes of its mobs' long-term agents (`meta/identity/*` on the
    /// stdio gateway and the Console, and the agents' identity tools) under
    /// `policy`, beside the reads it serves since its identity runtime was
    /// installed. A launch attaches it once, before its identity bootstrap.
    /// `false` when the runtime serves no identities: there is nothing to
    /// attach it to.
    ///
    /// The policy is the launch's one policy: each mob the launch hosts
    /// beside its launch mob gets the family of its own agents under it,
    /// when that mob's identity plane is composed, and the mobs composed
    /// before are given it now.
    pub fn attach_identity_policy(
        &self,
        policy: Arc<IdentityCreationPolicy>,
        options: IdentityFamilyOptions,
    ) -> bool {
        let Some(identities) = self.identity_runtime_ref().cloned() else {
            return false;
        };
        self.say_identity_policy_to_host_mobs(LaunchIdentityPolicy {
            policy: Arc::clone(&policy),
            options: options.clone(),
            decisions: self.durable_decisions().clone(),
        });
        self.attach_identity_gate(&identities, Some(policy), options);
        true
    }

    /// Attach the family of a launch without an identity policy to
    /// `identities`, as their install does: its reads are served and every
    /// change is refused, until [`Self::attach_identity_policy`] gives the
    /// launch's policy. It builds one value: nothing is read and nothing is
    /// started.
    pub(crate) fn attach_identity_reads(&self, identities: &Arc<IdentityRuntime>) {
        self.attach_identity_gate(identities, None, IdentityFamilyOptions::new());
    }

    fn attach_identity_gate(
        &self,
        identities: &Arc<IdentityRuntime>,
        policy: Option<Arc<IdentityCreationPolicy>>,
        options: IdentityFamilyOptions,
    ) {
        let changes_enabled = policy.is_some();
        let (mut gate, executor) = family_gate(self.mob_runtime(), identities, policy, &options);
        if changes_enabled {
            // The changes a person decides: held in the runtime's durable
            // decisions, and carried out through the same executor by a
            // driver that runs only on a launch that serves changes. It is
            // the host's one driver of these kinds: a held change of a mob
            // the host serves beside the launch mob is carried out through
            // that mob's own holder, which the families answer.
            let decisions = held_changes(
                self.mob_runtime(),
                &gate,
                executor,
                &options,
                self.durable_decisions(),
            )
            .with_families(
                self.held_change_families(self.mob_runtime().handle().mob_id().clone(), identities),
            );
            // A create under an id withdraws what is still held for an
            // earlier mob of the id.
            self.mob_runtime()
                .private_owners()
                .bind_create_release(Arc::new(HeldChangesOfAnEarlierMob(
                    self.durable_decisions().clone(),
                )));
            let driver = if tokio::runtime::Handle::try_current().is_ok() {
                match decisions.spawn_driver(
                    self.decision_approver_currentness(),
                    DecisionExecutorDriver::DEFAULT_TICK,
                ) {
                    Ok(driver) => driver,
                    Err(error) => {
                        tracing::warn!(
                            error = ?error,
                            "approved changes of agents are not carried out: their driver did \
                             not start"
                        );
                        None
                    }
                }
            } else {
                tracing::warn!(
                    "approved changes of agents are not carried out: the identity policy was \
                     attached outside an async runtime"
                );
                None
            };
            gate = gate.with_decisions(decisions, driver, self.durable_decisions().owner().clone());
        }
        identities.attach_identity_gate(Arc::new(gate), changes_enabled);
    }

    /// The family of changes and reads of this runtime's long-term agents:
    /// `None` when the runtime serves no identities.
    pub fn identity_family(&self) -> Option<Arc<dyn IdentityFamily>> {
        self.identity_runtime_ref()
            .and_then(|identities| identities.identity_family())
    }

    /// The family as a caller that sees the agents `seen` admits calls it
    /// (the Console's callers, under its access rules): a peer that caller
    /// may not see is answered as a name no agent holds.
    pub fn identity_family_seen_by(
        &self,
        seen: Arc<dyn PeerVisibility>,
    ) -> Option<Arc<dyn IdentityFamily>> {
        self.identity_runtime_ref()
            .and_then(|identities| identities.identity_family_seen_by(seen))
    }

    /// Whether this runtime serves changes of its long-term agents: true
    /// exactly when its launch attached an identity policy that is present
    /// and enabled. The reads of the family are served either way.
    pub fn identity_changes_enabled(&self) -> bool {
        self.identity_runtime_ref()
            .is_some_and(|identities| identities.identity_changes_enabled())
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::identity_creation::{ArchiveIdentitySpec, RequestEnvelope};
    use crate::identity_first::AgentAddressability;

    #[test]
    fn instruction_selection_is_only_for_the_qualified_author_and_one_section() {
        use meerkat_core::{PrincipalKind, PrincipalRef, TrustDomainId};

        let person = |domain: &str| {
            PrincipalRef::in_domain(
                PrincipalKind::Human,
                "author",
                TrustDomainId::new(domain).expect("domain"),
            )
            .expect("qualified human")
        };
        let speaker = person("writers.example");
        let other = person("other.example");
        let author =
            ChangeRequester::human(DecisionPrincipalKey::of(&speaker).expect("key").as_str());
        let mut update = UpdateAgent::new("scout", Sha256Digest::of(b"before"));
        update.request_id = Some("save".into());
        update.set.instructions = Some(vec!["One message".into()]);
        let call = |requester: &ChangeRequester, update: UpdateAgent| {
            IdentityChangeCall::from_surface(
                OperationId::for_request(&requester.recorded(), "save").expect("operation"),
                IdentityChangeSpec::Update(update),
                ToolsBySurface::Left,
            )
        };
        let save = call(&author, update.clone());
        let console = InstructionEditor::ConsoleAuthor;
        let operator = crate::rpc::identity_methods::stdio_requester();
        let host_save = call(&operator, update.clone());
        let stdio = InstructionEditor::StdioOperator;
        assert!(stdio.permits(&speaker, &operator, &host_save));
        assert!(!stdio.permits(&speaker, &author, &save));
        assert!(!stdio.permits(&speaker, &operator, &save));
        assert!(!stdio.permits(&speaker, &ChangeRequester::host("rpc"), &host_save));
        assert!(!console.permits(&speaker, &operator, &host_save));
        assert!(console.permits(&speaker, &author, &save));
        assert!(!console.permits(&other, &author, &save));
        let host = ChangeRequester::host_operator("console");
        let wrong = call(&host, update.clone());
        assert!(!stdio.permits(&speaker, &host, &wrong));
        assert!(!console.permits(&speaker, &host, &wrong));
        assert!(!console.permits(&speaker, &author, &wrong));
        let mut mixed = update.clone();
        mixed.set.display_name = Some("New".into());
        assert!(!stdio.permits(&speaker, &operator, &call(&operator, mixed.clone())));
        assert!(!console.permits(&speaker, &author, &call(&author, mixed)));
        update.set.instructions = Some(vec!["One".into(), "message".into()]);
        assert!(!stdio.permits(&speaker, &operator, &call(&operator, update.clone())));
        assert!(!console.permits(&speaker, &author, &call(&author, update)));
    }

    /// A member spawn log whose read does not return until the row opens
    /// it, and then holds the spawns it was given.
    struct HeldLog {
        opened: tokio::sync::watch::Receiver<bool>,
        spawns: Vec<crate::private_owners::MemberJournalStep>,
    }

    #[async_trait::async_trait]
    impl crate::private_owners::MemberSpawnLog for HeldLog {
        async fn spawns_after(
            &self,
            cursor: u64,
            _limit: usize,
        ) -> Result<Option<crate::private_owners::MemberSpawnPage>, String> {
            let mut opened = self.opened.clone();
            let _ = opened.wait_for(|opened| *opened).await;
            Ok((cursor == 0).then(|| (self.spawns.clone(), 2)))
        }
    }

    /// While the record of the members' persons owes a first read, it
    /// cannot say whose a member it did not build is: the gate keeps every
    /// such member on the closed side, as a member that asks for no change
    /// of agents, until the read has landed. Then a member the log names a
    /// person for stays there, and a member it names none for, and a name
    /// it does not hold, do not.
    #[tokio::test]
    async fn a_member_the_record_cannot_tell_yet_is_on_the_closed_side_of_the_gate() {
        const OWNER: &str = "console-caller:v1:aa";
        let spawn = |member: &str, labels: BTreeMap<String, String>, cursor: u64| {
            crate::private_owners::MemberJournalStep::seated(
                "mob", member, &labels, false, cursor, 0,
            )
        };
        let (open, opened) = tokio::sync::watch::channel(false);
        let log = HeldLog {
            opened,
            spawns: vec![
                spawn(
                    "side",
                    BTreeMap::from([(
                        crate::access::PRIVATE_TO_LABEL.to_owned(),
                        OWNER.to_owned(),
                    )]),
                    1,
                ),
                spawn("open", BTreeMap::new(), 2),
            ],
        };
        let owners = crate::private_owners::PrivateOwners::default();
        let read = {
            let owners = owners.clone();
            tokio::spawn(async move { owners.seeded(&log).await.landed() })
        };
        while !owners.first_read_pending() {
            tokio::task::yield_now().await;
        }
        for member in ["side", "open", "nobody"] {
            assert!(
                PrivateMembers::is_private(&owners, "mob", member),
                "`{member}`: while the read is owed the gate keeps the member on the closed side"
            );
        }

        open.send(true).expect("the read is waiting");
        assert!(read.await.expect("the read ends"), "the read landed");
        assert!(
            PrivateMembers::is_private(&owners, "mob", "side"),
            "the log names a person for the member"
        );
        assert!(
            !PrivateMembers::is_private(&owners, "mob", "open"),
            "the log names no person for the member"
        );
        assert!(
            !PrivateMembers::is_private(&owners, "mob", "nobody"),
            "a name the log of a mob that is read does not hold is no member kept apart"
        );
    }

    /// A created agent as the gate read it, with what the roster pass says
    /// of its name.
    fn agent(roster_listing_superseded: bool) -> AgentFacts {
        let spec = row_spec(&DurableAgentSpec {
            identity: AgentIdentity::parse("scout").expect("a name"),
            profile: meerkat_mob::ProfileName::from("worker"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        })
        .expect("a row spec");
        AgentFacts {
            name: "scout".to_owned(),
            spec_digest: digest_of(&spec).expect("a digest"),
            spec,
            revision: Some(1),
            build_release_owed: Some(false),
            configured: false,
            readiness: AgentReadiness::Dormant,
            archived: false,
            provenance: None,
            peers: Vec::new(),
            roster_listing_superseded,
            awaited: None,
        }
    }

    /// An agent the host's roster lists while it is served from its record
    /// says so on every read of the family, under one member that is
    /// written only when it is so: the agent of a list and of a get, its
    /// directory entry, and the plan of a change of it.
    #[test]
    fn an_agent_its_roster_lists_and_its_record_serves_says_so_on_every_read() {
        let policy = IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "approval": {"rules": [{"change": ["archive"], "outcome": {"kind": "allow"}}]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled");
        for listed in [true, false] {
            let agent = agent(listed);
            let member = |value: Value| value.get("roster_listing_superseded").cloned();
            let expected = listed.then_some(json!(true));
            assert_eq!(
                member(serde_json::to_value(agent.summary()).expect("a list entry")),
                expected,
                "the agent of a list"
            );
            assert_eq!(
                member(serde_json::to_value(agent.record()).expect("a get")),
                expected,
                "the agent of a get"
            );
            assert_eq!(
                member(
                    serde_json::to_value(IdentityGate::directory_peer(Some(&policy), &agent))
                        .expect("a directory entry")
                ),
                expected,
                "its directory entry"
            );
            // The plan of a change of it carries what the judged change
            // read of its target.
            let normalized = normalize_archive(
                &policy,
                &RequesterFacts::host("ops"),
                RequestEnvelope::default(),
                &agent.entry(&policy),
                &ArchiveIdentitySpec::new("scout", agent.spec_digest.clone()),
            )
            .expect("the archive normalizes");
            let archive = normalized.plan.clone();
            let judged = Judged::of(normalized, &agent);
            assert_eq!(judged.roster_listing_superseded, listed);
            let mut plan = ChangePlan::new(
                archive.kind(),
                archive.change,
                archive.timeout_ms,
                agent.spec_digest.clone(),
                agent.spec_digest.clone(),
                "",
            );
            plan.roster_listing_superseded = judged.roster_listing_superseded;
            assert_eq!(
                member(serde_json::to_value(plan).expect("a plan")),
                expected,
                "the plan of a change of it"
            );
        }
    }

    /// The refusal of a change on a launch without an enabled identity
    /// policy says its sentence with single spaces between the words: a
    /// caller shows the sentence as it is given.
    #[test]
    fn the_refusal_of_a_launch_without_a_policy_says_its_sentence_with_single_spaces() {
        for kind in [
            IdentityRefusalKind::ChangeDenied {
                change: ChangeClass::Create,
            },
            IdentityRefusalKind::ToolsChangeDenied,
        ] {
            assert_eq!(
                no_policy(kind).detail(),
                "This launch gives no identity creation policy, so no agent is created or changed \
                 at run time: nothing was changed. Its agents are still read."
            );
        }
    }
}

/// Rows of the gate's read of the mobs a session owns, for a mob its host
/// kept past its owner session's archive.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used)]
mod kept_mob_rows {
    use super::*;
    use crate::identity_creation::executor::{OwnedMobsJudgement, judgement_of};

    /// A mob definition with the one profile a create asks for.
    fn definition(id: &str) -> meerkat_mob::MobDefinition {
        let mut definition = meerkat_mob::MobDefinition::explicit(meerkat_mob::MobId::from(id));
        let profile: meerkat_mob::profile::Profile =
            serde_json::from_value(serde_json::json!({ "model": "claude-sonnet-4-5" }))
                .expect("a profile");
        definition.profiles.insert(
            meerkat_mob::ProfileName::from("worker"),
            meerkat_mob::ProfileBinding::Inline(Box::new(profile)),
        );
        definition
    }

    /// A mob its host kept past its owner session's archive does not stand
    /// in the way of the archive or removal of the agent whose session owns
    /// it: the read does not count it among the mobs that end with the
    /// archive, and the judgement names no mob. A mob of the same session
    /// that was not kept is counted and refuses the change with `owns_mobs`,
    /// which names that mob and not the kept one.
    #[tokio::test]
    async fn a_kept_mob_does_not_refuse_its_owners_archive_and_an_unkept_one_does() {
        let state = meerkat_mob_mcp::MobMcpState::new_in_memory();
        let owner = meerkat_core::SessionId::new();
        let kept = state
            .mob_create_definition_with_owner_bridge_session(
                definition("gate-kept"),
                owner.clone(),
                true,
                false,
            )
            .await
            .expect("create the mob the host keeps");
        let keep = state
            .handle_for(&kept)
            .await
            .expect("the handle of the mob the host keeps")
            .clear_owner_archive_cleanup()
            .await;
        assert!(
            matches!(keep, Ok(meerkat_mob::OwnerArchiveCleanupClear::Cleared)),
            "setup: the host's keep is recorded: {keep:?}"
        );
        let owned = HostedOwnedMobs(Arc::clone(&state));

        // The kept mob alone.
        let read = owned
            .read_ending_with_archive_of(&owner)
            .await
            .expect("the owned mobs read");
        let counted_alone = (
            read.ending_with_archive.clone(),
            read.quarantined.len(),
            read.not_known.len(),
        );
        let judged_alone = judgement_of(read);

        // With a mob of the same session that was not kept.
        let bare = state
            .mob_create_definition_with_owner_bridge_session(
                definition("gate-bare"),
                owner.clone(),
                true,
                false,
            )
            .await
            .expect("create the mob that is not kept");
        let read = owned
            .read_ending_with_archive_of(&owner)
            .await
            .expect("the owned mobs read");
        let counted_both = (
            read.ending_with_archive.clone(),
            read.quarantined.len(),
            read.not_known.len(),
        );
        let judged_both = judgement_of(read);
        println!(
            "OWNED MOBS AT THE GATE | (ending with the archive, quarantined, not known) | the \
             kept mob alone: {counted_alone:?}, judged {judged_alone:?} | with a mob that was \
             not kept: {counted_both:?}, judged {judged_both:?}"
        );

        assert_eq!(
            counted_alone,
            (Vec::new(), 0, 0),
            "the kept mob is not counted among the mobs that end with the archive"
        );
        assert_eq!(
            judged_alone,
            OwnedMobsJudgement::OwnsNone,
            "the kept mob does not refuse the change"
        );
        assert_eq!(
            counted_both,
            (vec![bare.clone()], 0, 0),
            "the mob that was not kept is counted, and the kept one is not"
        );
        assert_eq!(
            judged_both,
            OwnedMobsJudgement::Owns(
                IdentityRefusal::new(IdentityRefusalKind::OwnsMobs {
                    count: 1,
                    mobs: Some(vec![bare.to_string()]),
                })
                .at("name")
            ),
            "the mob that was not kept refuses the change, and `owns_mobs` names it alone"
        );
    }
}
