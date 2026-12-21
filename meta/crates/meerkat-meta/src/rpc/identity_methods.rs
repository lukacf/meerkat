//! `meta/identity/*`: the changes and reads of a mob's long-term agents.
//!
//! One family, served by the same handlers on the stdio gateway (to its SDK
//! host, the operator) and on the Console RPC (to its caller, under the
//! access actions). A handler owns no meaning: it attributes the requester
//! from its transport, names the operation
//! ([`OperationId::for_request`]), reads the request as every surface
//! writes it (`identity_creation::family`) and calls the family
//! ([`IdentityFamily`]), which applies the host's rules and commits through
//! the executor seam.
//!
//! Writes: `create`, `update`, `archive`, `unarchive`, `remove`, `adopt`,
//! `withdraw`, `changes_hold`, `settle_preparation`. Reads: `list`, `get`,
//! `operation`, `directory`, `plan`. A read never wakes an agent.
//!
//! A change names its operation with `request_id`, which a host method
//! requires: the same requester and `request_id` with the same request
//! answer the same state again and write nothing, and another request under
//! them is refused `operation_reused`. The id is namespaced by the
//! requester, so two requesters that choose the same `request_id` name two
//! operations.
//!
//! A committed or pending change answers its typed outcome
//! ([`IdentityOutcome::to_json`]: `done`, `pending_decision`,
//! `pending_preparation`). Every refusal, of a write or of a read, is one
//! JSON-RPC error: code [`IDENTITY_REFUSED_CODE`], the refusal's sentence
//! as its message, and the refusal as its `data`
//! ([`IdentityRefusal::to_refused`]): `kind` from the closed vocabulary,
//! `field` (a path into the request, when the refusal concerns one field),
//! `retryable`, `detail`, and the kind's own members. Params that are not
//! what a method takes are that error too, of kind `invalid_request`.
//!
//! `meta/delete_identity` and `meta/identity/remove` differ: the first gives
//! an agent a fresh life and keeps it (its name, its record and its place
//! in the mob stay); the second retires the name for good.

use meerkat_mob::MobHandle;
use serde_json::{Map, Value, json};

use super::{JSONRPC_VERSION, JsonRpcError, JsonRpcResponse};
use crate::access::AccessView;
use crate::identity_creation::{
    AgentRef, AgentSummary, ChangeRequester, ChangesHoldRequest, CreateWithModels, GetAgent,
    IdentityChangeCall, IdentityChangeSpec, IdentityFamily, IdentityOutcome, IdentityRead,
    IdentityReadAnswer, IdentityRefusal, IdentityRefusalKind, ListAgents, OperationId,
    OperationRef, OperationState, ReadDirectory, ReadTools, RequestProblem, ToolsChangeRefusal,
    UpdateAgent, WithdrawRequest,
};
use crate::identity_creation::{SettlePreparation, SettlePreparationCall};

/// Release an agent from configuration: from the adoption on it is changed
/// at run time and configuration no longer declares it.
pub(crate) const IDENTITY_ADOPT: &str = "meta/identity/adopt";
/// One agent, in full.
pub(crate) const IDENTITY_GET: &str = "meta/identity/get";
/// A page of the mob's agents.
pub(crate) const IDENTITY_LIST: &str = "meta/identity/list";
/// The state of one operation.
pub(crate) const IDENTITY_OPERATION: &str = "meta/identity/operation";
/// Create 1 to 256 agents, all or nothing.
pub(crate) const IDENTITY_CREATE: &str = "meta/identity/create";
/// Update one agent.
pub(crate) const IDENTITY_UPDATE: &str = "meta/identity/update";
/// Archive one agent.
pub(crate) const IDENTITY_ARCHIVE: &str = "meta/identity/archive";
/// Unarchive one archived agent.
pub(crate) const IDENTITY_UNARCHIVE: &str = "meta/identity/unarchive";
/// Remove one agent for good.
pub(crate) const IDENTITY_REMOVE: &str = "meta/identity/remove";
/// Withdraw a change whose decision is still held.
pub(crate) const IDENTITY_WITHDRAW: &str = "meta/identity/withdraw";
/// Hold or release the mob's changes of agents.
pub(crate) const IDENTITY_CHANGES_HOLD: &str = "meta/identity/changes_hold";
/// What the caller may name in a create or an update.
pub(crate) const IDENTITY_DIRECTORY: &str = "meta/identity/directory";
/// The outcome and the rendering a change would get; nothing is held.
pub(crate) const IDENTITY_PLAN: &str = "meta/identity/plan";
/// Settle the preparation of an agent that awaits it: the host's
/// operator's.
pub(crate) const IDENTITY_SETTLE_PREPARATION: &str = "meta/identity/settle_preparation";
/// The tool units of an agent, or of a profile alone: what is stored, what
/// the next build mounts, what is mounted now and whether it can be used.
pub(crate) const IDENTITY_TOOLS_READ: &str = "meta/identity/tools";

/// The kind a surface gives the read of an agent's tools for a caller its
/// read-only Console refuses every change of.
pub(crate) const TOOLS_CHANGE_READ_ONLY: &str = "read_only";
/// The kind a surface gives the read of an agent's tools on a candidate
/// launch, which refuses every change of agents.
pub(crate) const TOOLS_CHANGE_CANDIDATE_LAUNCH: &str = "candidate_launch";
/// The kind a surface gives the read of an agent's tools for a caller its
/// access layer refuses a change of tool overrides: every such change, or
/// a change of the agent the read names. The family's own read gives the
/// same kind for an agent the caller's view gives it no right on
/// (`ToolsChangeRefusal::access_denied`).
pub(crate) const TOOLS_CHANGE_ACCESS_DENIED: &str = "access_denied";

/// What a surface answers a change of tool overrides its caller may not
/// make: its own refusal, for the agent an update names (`None` for a
/// create).
pub(crate) type ToolsDenied = fn(Option<&str>) -> JsonRpcError;

/// How a surface judges a change of tool overrides by its caller.
#[derive(Clone, Copy)]
pub(crate) enum SurfaceTools {
    /// It judges none: the family alone does. The stdio gateway's host,
    /// and an administrator of the Console's access configuration.
    Left,
    /// It refuses its caller every one, with this refusal, before the
    /// family reads the request: a Console whose access rules are not
    /// enforced, or that has no access configuration, for every caller
    /// who is no administrator. No rule says which agents such a caller
    /// is given. The launch's own family is told so, and refuses an update
    /// that carries a stored set.
    Refused(ToolsDenied),
    /// It refuses its caller every one, with this refusal, and nobody
    /// else is told: the mob is served by a family that is not the
    /// launch's own, which is handed no view of the caller and reads
    /// nothing of the caller's surface. So the surface refuses by itself,
    /// before that family is called, a request that names tool overrides
    /// and an update that moves or relabels an agent whose record holds
    /// some. A Console says this for every caller who is no administrator
    /// where such a family serves the mob, with access rules enforced or
    /// not.
    RefusedAlone(ToolsDenied),
    /// It judges each by the caller's right on the agent the change is
    /// about, under its access rules: the family asks the caller's view
    /// ([`crate::identity_creation::PeerVisibility::may_change_tools`])
    /// of the agent as it is, as an update leaves it and as a create
    /// makes it, and the surface answers a change the view refuses with
    /// this refusal. Only where the launch's own family serves the mob:
    /// no other family is handed the caller's view.
    ByRight(ToolsDenied),
}

impl SurfaceTools {
    /// The surface's refusal of every change of tools by its caller, where
    /// it refuses them all.
    fn refuses_every_change(self) -> Option<ToolsDenied> {
        match self {
            Self::Refused(denied) | Self::RefusedAlone(denied) => Some(denied),
            Self::Left | Self::ByRight(_) => None,
        }
    }

    /// The surface's own refusal of a change of tools, where it has one:
    /// what it answers a change the family refused for it.
    fn denied(self) -> Option<ToolsDenied> {
        match self {
            Self::Refused(denied) | Self::RefusedAlone(denied) | Self::ByRight(denied) => {
                Some(denied)
            }
            Self::Left => None,
        }
    }

    /// What the family is told of the surface with a change.
    fn as_the_family_reads_it(self) -> crate::identity_creation::ToolsBySurface {
        use crate::identity_creation::ToolsBySurface;
        match self {
            Self::Left => ToolsBySurface::Left,
            Self::Refused(_) | Self::RefusedAlone(_) => ToolsBySurface::Refused,
            Self::ByRight(_) => ToolsBySurface::ByRight,
        }
    }
}

/// Whether the access rules of `view` give its caller `action` on the
/// agent `name` as this record reads it: its profile as its role, and its
/// labels.
fn view_allows_record(
    view: &AccessView,
    action: &str,
    name: &str,
    profile: &str,
    labels: &std::collections::BTreeMap<String, String>,
) -> bool {
    view.decide_agent_with_attributes(
        action,
        &crate::access::AgentResourceAttributes {
            identity: name.to_owned(),
            agent_id: None,
            role: Some(profile.to_owned()),
            labels: labels.clone(),
        },
    )
    .is_allow()
}

/// The refusal of a create, or of the plan of one, that would make an
/// agent with tool overrides its caller has no right on, on a surface that
/// judges by that right ([`SurfaceTools::ByRight`]): the surface's own
/// refusal. The surface asks its own view of each such agent AS THE FAMILY
/// READS THE REQUEST (its name, its profile and its labels), before the
/// family is asked. A surface that has no view to ask refuses such a
/// create.
///
/// The access rules read an agent's lineage and its owner from labels only
/// Meta writes (`spawned_by`, `side_chat_of`, the private owner). A
/// request that writes one of Meta's own label keys could steer the ask,
/// so such a create is refused first, with the refusal the family gives
/// it: `reserved_key` at the agent's labels.
///
/// `None` for every other request, for one the family cannot read (which
/// it refuses itself), and on every other surface. The family asks its
/// caller's view the same of the agent as it normalizes it, and of an
/// update.
fn create_refused_for_its_tools(
    surface: &IdentityFamilySurface<'_>,
    method: &str,
    params: &Value,
) -> Option<JsonRpcError> {
    let SurfaceTools::ByRight(denied) = surface.tools else {
        return None;
    };
    let change = match method {
        IDENTITY_CREATE => IdentityChangeSpec::from(CreateWithModels::parse(params.clone()).ok()?),
        IDENTITY_PLAN => planned_change(params).ok()?,
        _ => return None,
    };
    let create = change.create_agents()?;
    if !create
        .agents
        .iter()
        .any(|agent| agent.tool_overrides.is_some())
    {
        return None;
    }
    let written_by_meta_alone = create.agents.iter().enumerate().find_map(|(index, agent)| {
        agent
            .labels
            .keys()
            .find(|key| crate::identity_creation::META_RESERVED_LABEL_KEYS.contains(&key.as_str()))
            .map(|key| (index, key.clone()))
    });
    if let Some((index, key)) = written_by_meta_alone {
        return Some(refused(
            &IdentityRefusal::new(IdentityRefusalKind::ReservedKey { key })
                .at(format!("agents[{index}].labels")),
        ));
    }
    let given = |agent: &crate::identity_creation::AgentSpec| {
        surface.access.is_some_and(|view| {
            view_allows_record(
                view,
                crate::access::ACTION_AGENT_TOOL_GRANTS_MANAGE,
                &agent.name,
                &agent.profile,
                &agent.labels,
            )
        })
    };
    create
        .agents
        .iter()
        .any(|agent| agent.tool_overrides.is_some() && !given(agent))
        .then(|| denied(None))
}

/// The refusal of an update, or of the plan of one, that would carry the
/// tool overrides an agent's record holds, on a surface that refuses its
/// caller every change of tools by itself ([`SurfaceTools::RefusedAlone`]):
/// the surface's own refusal, for the agent the update names. The update
/// names no tool overrides (one that does is refused before this); it
/// moves the agent or changes its labels, and the agent's row in the mob's
/// identity store holds a set. No family is told on such a surface to
/// refuse the carried set, so the surface reads the row itself. A row it
/// cannot read is refused as one that holds a set. `None` for every other
/// request, for one the family cannot read, and on every other surface.
async fn carried_set_refused_by_the_surface_alone(
    surface: &IdentityFamilySurface<'_>,
    method: &str,
    params: &Value,
) -> Option<JsonRpcError> {
    let SurfaceTools::RefusedAlone(denied) = surface.tools else {
        return None;
    };
    let change = match method {
        IDENTITY_UPDATE => IdentityChangeSpec::Update(parse::<UpdateAgent>(params).ok()?),
        IDENTITY_PLAN => planned_change(params).ok()?,
        _ => return None,
    };
    let IdentityChangeSpec::Update(update) = change else {
        return None;
    };
    let set = &update.set;
    if set.profile.is_none() && set.labels.is_none() && set.labels_remove.is_empty() {
        return None;
    }
    // An agent the caller may not view is answered as a name no agent
    // holds, without its row being read: the surface's own refusal names
    // the agent, and given only where the row holds a set it would tell
    // such a caller that the agent exists and holds one.
    if surface
        .access
        .is_some_and(|view| !view.can_view_agent(&update.name))
    {
        return Some(refused(
            &IdentityRefusal::new(IdentityRefusalKind::IdentityUnknown).at("name"),
        ));
    }
    match crate::identity_creation::agent_holds_tool_overrides(surface.mob, &update.name).await {
        Ok(false) => None,
        Ok(true) | Err(_) => Some(denied(Some(&update.name))),
    }
}

/// The family, one registry every surface derives its dispatch arm, its
/// read/write split and its advertised methods from.
pub(crate) const IDENTITY_FAMILY_METHODS: &[&str] = &[
    IDENTITY_ADOPT,
    IDENTITY_GET,
    IDENTITY_LIST,
    IDENTITY_OPERATION,
    IDENTITY_CREATE,
    IDENTITY_UPDATE,
    IDENTITY_ARCHIVE,
    IDENTITY_UNARCHIVE,
    IDENTITY_REMOVE,
    IDENTITY_WITHDRAW,
    IDENTITY_CHANGES_HOLD,
    IDENTITY_DIRECTORY,
    IDENTITY_PLAN,
    IDENTITY_SETTLE_PREPARATION,
    IDENTITY_TOOLS_READ,
];

/// The JSON-RPC code of every refusal of the family. Its `data` is the
/// refusal as every surface writes it: `kind` (the closed vocabulary),
/// `field` when the refusal concerns one field of the request, `retryable`,
/// `detail`, and the kind's own members.
pub const IDENTITY_REFUSED_CODE: i64 = -32058;

/// The host surface of the stdio gateway's caller: its SDK host, the
/// operator. A rule selects it with `requester: {"kind": "host", "surface":
/// "rpc"}`.
pub const HOST_RPC_SURFACE: &str = "rpc";

/// The member of a plan's params that names the change it plans, by its
/// token ([`PlannedChange`]). The other members are that change's own
/// params.
pub(crate) const PLAN_CHANGE_MEMBER: &str = "change";

/// The changes a plan plans: the one table of a plan's `change` member.
/// The family reads a plan's change through it ([`planned_change`]), and a
/// surface's access layer judges a plan as the method that makes the change
/// it names ([`Self::method`]), so the two never read the member apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlannedChange {
    Create,
    Update,
    Archive,
    Unarchive,
    Remove,
    Adopt,
}

impl PlannedChange {
    /// Every change a plan plans.
    pub(crate) const ALL: [Self; 6] = [
        Self::Create,
        Self::Update,
        Self::Archive,
        Self::Unarchive,
        Self::Remove,
        Self::Adopt,
    ];

    /// The change's token in a plan's `change` member: the token of the
    /// change itself ([`IdentityChangeSpec::token`]).
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Archive => "archive",
            Self::Unarchive => "unarchive",
            Self::Remove => "remove",
            Self::Adopt => "adopt",
        }
    }

    /// The method that makes the change.
    pub(crate) const fn method(self) -> &'static str {
        match self {
            Self::Create => IDENTITY_CREATE,
            Self::Update => IDENTITY_UPDATE,
            Self::Archive => IDENTITY_ARCHIVE,
            Self::Unarchive => IDENTITY_UNARCHIVE,
            Self::Remove => IDENTITY_REMOVE,
            Self::Adopt => IDENTITY_ADOPT,
        }
    }

    /// The change `token` names, if it names one.
    fn named(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|change| change.token() == token)
    }

    /// The change a plan's params name, read as written: `None` where
    /// `change` is absent, is no string or names no change. The family
    /// refuses such a plan ([`planned_change`]).
    pub(crate) fn of_params(params: &Value) -> Option<Self> {
        params
            .get(PLAN_CHANGE_MEMBER)
            .and_then(Value::as_str)
            .and_then(Self::named)
    }
}

/// The member of a create's agent and of an update's `set` that carries the
/// agent's tool overrides.
pub(crate) const TOOL_OVERRIDES_MEMBER: &str = "tool_overrides";

/// Whether the params of a create, of an update, or of the plan of either
/// carry tool overrides: an agent of `agents`, or the update's `set`, has
/// the member with any value but null. An empty value counts: it returns
/// the agent to its profile's tools, which changes them. A surface's access
/// layer asks this before the family reads the request, so it reads the
/// params as written and judges nothing else of them.
///
/// It reads the params as written, and the family reads them through typed
/// requests, which serde also reads from a JSON array, by position: a `set`
/// written as an array has no key to find and still spells the member. So
/// the answer never depends on the spelling: a `set` or an agent that is
/// present and is no JSON object, and an `agents` that is no list, counts
/// as carrying them. (The family refuses each as malformed,
/// [`written_by_position`]; a caller who may not set tool overrides is
/// refused for the attempt first.) A null is absent, as the typed request
/// reads it.
#[must_use]
pub(crate) fn carries_tool_overrides(params: &Value) -> bool {
    let carried = |holder: &Value| match holder {
        Value::Null => false,
        Value::Object(members) => members
            .get(TOOL_OVERRIDES_MEMBER)
            .is_some_and(|overrides| !overrides.is_null()),
        _ => true,
    };
    params.get("set").is_some_and(carried)
        || params.get("agents").is_some_and(|agents| match agents {
            Value::Null => false,
            Value::Array(agents) => agents.iter().any(carried),
            _ => true,
        })
}

/// The refusal of a create, an update or the plan of either that writes
/// `set`, an agent of `agents`, or the `tool_overrides` of either, as
/// anything but a JSON object: `invalid_request` (`malformed`) at that
/// member. Asked before anything else is read of the request, on every
/// surface. A typed request is also read from a JSON array, by position,
/// so such a value could spell members that no key names; the family
/// reads these from objects alone. A null is left to the typed request,
/// which refuses it or reads it as absent.
fn written_by_position(method: &str, params: &Value) -> Option<IdentityRefusal> {
    if !matches!(method, IDENTITY_CREATE | IDENTITY_UPDATE | IDENTITY_PLAN) {
        return None;
    }
    let no_object = |value: &Value| !matches!(value, Value::Null | Value::Object(_));
    let malformed = |field: String| {
        IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Malformed,
        })
        .with_detail(format!(
            "{field} is a JSON object, with its members by name: write it as one."
        ))
        .at(field)
    };
    // The first member of `holder`, written at `path`, that is no object:
    // the holder itself, then its tool overrides.
    let first_in = |holder: &Value, path: String| {
        if no_object(holder) {
            return Some(malformed(path));
        }
        holder
            .get(TOOL_OVERRIDES_MEMBER)
            .filter(|overrides| no_object(overrides))
            .map(|_| malformed(format!("{path}.{TOOL_OVERRIDES_MEMBER}")))
    };
    if let Some(refusal) = params
        .get("set")
        .and_then(|set| first_in(set, "set".to_owned()))
    {
        return Some(refusal);
    }
    params
        .get("agents")
        .and_then(Value::as_array)
        .and_then(|agents| {
            agents
                .iter()
                .enumerate()
                .find_map(|(index, agent)| first_in(agent, format!("agents[{index}]")))
        })
}

/// Whose tool overrides a request carries, as the family reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CarriedToolOverrides {
    /// Those of the agent an update names.
    OfAgent(String),
    /// Those of an agent a create makes.
    OfNewAgent,
}

impl CarriedToolOverrides {
    /// The agent an update names; none for a create.
    fn agent(&self) -> Option<&str> {
        match self {
            Self::OfAgent(name) => Some(name),
            Self::OfNewAgent => None,
        }
    }
}

/// Whose tool overrides a create, an update or the plan of either carries,
/// AS THE FAMILY READS THE REQUEST. `None` for a request that carries none,
/// and for one the family cannot read, which it refuses itself. The
/// decision whether a surface's caller may set tool overrides is taken on
/// this, the typed request, so it does not rest on how the params were
/// spelled.
fn typed_tool_overrides(method: &str, params: &Value) -> Option<CarriedToolOverrides> {
    let change = match method {
        IDENTITY_CREATE => IdentityChangeSpec::from(CreateWithModels::parse(params.clone()).ok()?),
        IDENTITY_UPDATE => IdentityChangeSpec::Update(parse::<UpdateAgent>(params).ok()?),
        IDENTITY_PLAN => planned_change(params).ok()?,
        _ => return None,
    };
    match change {
        IdentityChangeSpec::Create(create)
        | IdentityChangeSpec::CreateWithModels(CreateWithModels { create, .. }) => create
            .agents
            .iter()
            .any(|agent| agent.tool_overrides.is_some())
            .then_some(CarriedToolOverrides::OfNewAgent),
        IdentityChangeSpec::Update(update) => update
            .set
            .tool_overrides
            .is_some()
            .then_some(CarriedToolOverrides::OfAgent(update.name)),
        _ => None,
    }
}

/// The `outcome` of an operation no change committed under and no decision
/// is held for.
const OPERATION_UNKNOWN: &str = "unknown";

/// Whether `method` belongs to the family.
#[must_use]
pub(crate) fn is_identity_family_method(method: &str) -> bool {
    IDENTITY_FAMILY_METHODS.contains(&method)
}

/// Whether `method` reads, plans or changes one agent and answers an agent
/// its caller may not view by itself: the family, handed the caller's view
/// ([`ViewedAgents`]), answers such an agent `identity_unknown` at `name`,
/// exactly as a name no agent holds, and writes nothing. A surface's access
/// layer leaves that answer to it, so nothing tells the two apart. An
/// agent the caller may view is the access layer's to judge, as before.
#[must_use]
pub(crate) fn answers_an_unviewed_agent_itself(method: &str) -> bool {
    matches!(
        method,
        IDENTITY_GET
            | IDENTITY_PLAN
            | IDENTITY_UPDATE
            | IDENTITY_ARCHIVE
            | IDENTITY_UNARCHIVE
            | IDENTITY_REMOVE
            | IDENTITY_ADOPT
            | IDENTITY_TOOLS_READ
    )
}

/// Whether `method` changes something: a read-only Console and a candidate
/// launch refuse it.
#[must_use]
pub(crate) fn is_identity_family_mutating_method(method: &str) -> bool {
    matches!(
        method,
        IDENTITY_ADOPT
            | IDENTITY_CREATE
            | IDENTITY_UPDATE
            | IDENTITY_ARCHIVE
            | IDENTITY_UNARCHIVE
            | IDENTITY_REMOVE
            | IDENTITY_WITHDRAW
            | IDENTITY_CHANGES_HOLD
            | IDENTITY_SETTLE_PREPARATION
    )
}

/// Whether `method` is the host's operator's alone: the stdio gateway's SDK
/// host calls it, and the family refuses every other caller. A surface whose
/// callers are never the operator (the Console) advertises none.
#[must_use]
pub(crate) fn is_identity_family_operator_method(method: &str) -> bool {
    method == IDENTITY_SETTLE_PREPARATION
}

/// The requester of the stdio gateway's caller: the host's operator, on
/// the surface [`HOST_RPC_SURFACE`].
#[must_use]
pub(crate) fn stdio_requester() -> ChangeRequester {
    ChangeRequester::host_operator(HOST_RPC_SURFACE)
}

/// The requester of a Console caller: the verified person, by the key a
/// decision records that person under, or the host on its console surface
/// when the caller is no verified person. Never the host's operator.
#[must_use]
pub(crate) fn console_requester(person: Option<&str>) -> ChangeRequester {
    match person.map(str::trim).filter(|person| !person.is_empty()) {
        Some(person) => ChangeRequester::human(person),
        None => ChangeRequester::host(crate::identity_creation::CONSOLE_SURFACE),
    }
}

/// The agents a Console caller may view, as the family asks which agents a
/// caller may see: a peer the caller may not view is answered as a name no
/// agent holds. An agent the family read is decided again as its own record
/// reads it (its profile as its role, and its labels), so a rule about a
/// role or a label, and the rule about an agent private to a person, hold
/// for an agent no member is seated for. The same view answers whose tools
/// the caller may change: the agents its rules give it
/// `agent.tool_grants.manage` on, each decided on a record too.
pub(crate) struct ViewedAgents(pub(crate) AccessView);

impl ViewedAgents {
    /// Whether the caller's rules give it `action` on the agent `name` as
    /// this record reads it: its profile as its role, and its labels.
    fn allows_record(
        &self,
        action: &str,
        name: &str,
        profile: &str,
        labels: &std::collections::BTreeMap<String, String>,
    ) -> bool {
        view_allows_record(&self.0, action, name, profile, labels)
    }
}

impl crate::identity_creation::PeerVisibility for ViewedAgents {
    fn sees(&self, name: &str) -> bool {
        self.0.can_view_agent(name)
    }

    fn sees_every_agent(&self) -> bool {
        self.0.allows(crate::access::ACTION_RUNTIME_ADMIN)
    }

    fn sees_record(
        &self,
        name: &str,
        profile: &str,
        labels: &std::collections::BTreeMap<String, String>,
    ) -> bool {
        self.allows_record(crate::access::ACTION_AGENT_VIEW, name, profile, labels)
    }

    fn may_change_tools(
        &self,
        name: &str,
        profile: &str,
        labels: &std::collections::BTreeMap<String, String>,
    ) -> bool {
        self.allows_record(
            crate::access::ACTION_AGENT_TOOL_GRANTS_MANAGE,
            name,
            profile,
            labels,
        )
    }

    fn may_assign_tool(
        &self,
        name: &str,
        profile: &str,
        labels: &std::collections::BTreeMap<String, String>,
        unit: &str,
    ) -> bool {
        self.0.allows_tool_unit(
            &crate::access::AgentResourceAttributes {
                identity: name.to_owned(),
                agent_id: None,
                role: Some(profile.to_owned()),
                labels: labels.clone(),
            },
            unit,
        )
    }
}

/// What the surface a call arrived on hands the family.
pub(crate) struct IdentityFamilySurface<'a> {
    /// The mob the call acts in.
    pub(crate) mob: &'a MobHandle,
    /// The family: the host's rules over the executor seam.
    pub(crate) family: &'a dyn IdentityFamily,
    /// Who asks, as this transport attributed it.
    pub(crate) requester: ChangeRequester,
    /// The Console caller's access view: a list leaves out the agents the
    /// caller may not view. `None` on the stdio gateway.
    pub(crate) access: Option<&'a AccessView>,
    /// Why this surface refuses a change of tool overrides by this caller
    /// before the family is asked, as the kind its refusal carries
    /// ([`TOOLS_CHANGE_READ_ONLY`], [`TOOLS_CHANGE_CANDIDATE_LAUNCH`],
    /// [`TOOLS_CHANGE_ACCESS_DENIED`]); `None` where it hands such a change
    /// to the family. The read of an agent's tools says it, so that it
    /// never tells a caller it may change what the surface would refuse.
    /// Where the surface judges by the caller's right on an agent, it is
    /// said of the agent the read names.
    pub(crate) tools_change_refused: Option<&'static str>,
    /// How this surface judges a create, an update or the plan of either
    /// that carries tool overrides, and what it answers one its caller may
    /// not make. Where it refuses its caller every one, the family asks it
    /// of the request as it reads it ([`typed_tool_overrides`]), whatever
    /// the surface's own check of the params answered before.
    pub(crate) tools: SurfaceTools,
}

/// Serve `method` of the family: `None` for a method outside it.
pub(crate) async fn handle_identity_family_rpc(
    surface: &IdentityFamilySurface<'_>,
    method: &str,
    response_id: Value,
    params: &Value,
) -> Option<JsonRpcResponse> {
    // Before anything else is read of a change: it is written as objects,
    // and a caller its surface refuses every change of tool overrides sets
    // none, however the request spelled them. A surface that judges by
    // the caller's right on the agent asks it here of each agent a create
    // would make with tool overrides, before the family is asked. A
    // surface that refuses by itself, its mob served by a family that is
    // not the launch's own, also refuses an update that would carry a
    // stored set, which no family is told to refuse there.
    let refused_first = written_by_position(method, params)
        .map(|refusal| refused(&refusal))
        .or_else(|| {
            let denied = surface.tools.refuses_every_change()?;
            typed_tool_overrides(method, params).map(|carried| denied(carried.agent()))
        })
        .or_else(|| create_refused_for_its_tools(surface, method, params));
    let refused_first = match refused_first {
        Some(error) => Some(error),
        None => carried_set_refused_by_the_surface_alone(surface, method, params).await,
    };
    if let Some(error) = refused_first {
        return Some(JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(error),
        });
    }
    let answer = match method {
        IDENTITY_ADOPT => {
            change_of(surface, params, |agent: AgentRef| {
                IdentityChangeSpec::Adopt(agent)
            })
            .await
        }
        IDENTITY_GET => get(surface, params).await,
        IDENTITY_LIST => list(surface, params).await,
        IDENTITY_OPERATION => operation(surface, params).await,
        IDENTITY_CREATE => create(surface, params).await,
        IDENTITY_UPDATE => change_of(surface, params, IdentityChangeSpec::Update).await,
        IDENTITY_ARCHIVE => {
            change_of(surface, params, |agent: AgentRef| {
                IdentityChangeSpec::Archive(agent)
            })
            .await
        }
        IDENTITY_UNARCHIVE => {
            change_of(surface, params, |agent: AgentRef| {
                IdentityChangeSpec::Unarchive(agent)
            })
            .await
        }
        IDENTITY_REMOVE => {
            change_of(surface, params, |agent: AgentRef| {
                IdentityChangeSpec::Remove(agent)
            })
            .await
        }
        IDENTITY_WITHDRAW => withdraw(surface, params).await,
        IDENTITY_CHANGES_HOLD => changes_hold(surface, params).await,
        IDENTITY_DIRECTORY => directory(surface, params).await,
        IDENTITY_PLAN => plan(surface, params).await,
        IDENTITY_SETTLE_PREPARATION => settle_preparation(surface, params).await,
        IDENTITY_TOOLS_READ => tools(surface, params).await,
        _ => return None,
    };
    let (result, error) = match (answer, surface.tools.denied()) {
        (Ok(result), _) => (Some(result), None),
        // A change of tools the family refused because this surface
        // refuses its caller that change, named in the request or carried
        // by it (every change of tools, or this agent's): the surface's
        // own refusal, as for a request it refused itself.
        (Err(refusal), Some(denied)) if refusal.by_the_surface => {
            let agent = named_agent(method, params);
            (
                None,
                Some(answered_by_the_surface(denied, agent.as_deref(), &refusal)),
            )
        }
        // A caller that is not given lists is told how many mobs an agent
        // owns, and not which: they are another agent's.
        (Err(refusal), _) if surface.lists_schedules() => (None, Some(refused(&refusal))),
        (Err(refusal), _) => (None, Some(refused(&refusal.without_mob_list()))),
    };
    Some(JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result,
        error,
    })
}

/// The one error of the family: [`IDENTITY_REFUSED_CODE`], the refusal's
/// sentence as the message, and the refusal as `data`.
#[must_use]
pub(crate) fn refused(refusal: &IdentityRefusal) -> JsonRpcError {
    JsonRpcError {
        code: IDENTITY_REFUSED_CODE,
        message: refusal.detail(),
        data: Some(refusal.to_refused()),
    }
}

/// `params` as a `T`. Params that are not what the method takes (a missing
/// or unknown member, a value of another type) are refused
/// `invalid_request`, with the parser's words as the detail.
fn parse<T: serde::de::DeserializeOwned>(params: &Value) -> Result<T, IdentityRefusal> {
    let params = if params.is_null() {
        Value::Object(Map::new())
    } else {
        params.clone()
    };
    serde_json::from_value(params).map_err(|error| {
        IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Malformed,
        })
        .with_detail(format!("The request is malformed: {error}."))
    })
}

/// The requester's operation `request_id` names. A host method's change
/// names its operation: one without a `request_id` is refused.
fn named_request(
    surface: &IdentityFamilySurface<'_>,
    request_id: Option<&str>,
) -> Result<OperationId, IdentityRefusal> {
    let Some(request_id) = request_id else {
        return Err(IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Empty,
        })
        .at("request_id")
        .with_detail(
            "A change names its operation: send a request_id, and the same one again to read \
             the change's result.",
        ));
    };
    OperationId::for_request(&surface.requester.recorded(), request_id)
}

/// The change `change` as the requester's operation.
fn change_call(
    surface: &IdentityFamilySurface<'_>,
    change: IdentityChangeSpec,
) -> Result<IdentityChangeCall, IdentityRefusal> {
    let operation_id = named_request(surface, change.request_id())?;
    Ok(IdentityChangeCall::from_surface(
        operation_id,
        change,
        surface.tools.as_the_family_reads_it(),
    ))
}

/// The surface's own answer to a change of tools the family refused for
/// it (`refusal`), about `agent`: the surface's refusal as it gives it for
/// a request it refused itself, and, where the family refused one entry of
/// the choice (a family asked by a caller who adds single tools alone),
/// that entry's place in the request as the `field` of the refusal's data.
/// A refusal of the member as a whole says no field.
fn answered_by_the_surface(
    denied: ToolsDenied,
    agent: Option<&str>,
    refusal: &IdentityRefusal,
) -> JsonRpcError {
    let mut error = denied(agent);
    if let (Some(entry), Some(Value::Object(data))) =
        (refusal.entry_the_surface_names(), error.data.as_mut())
    {
        data.insert("field".to_owned(), Value::String(entry.to_owned()));
    }
    error
}

/// The agent an update, or the plan of one, names: the agent the surface's
/// refusal of a change of tools is about. `None` for a create.
fn named_agent(method: &str, params: &Value) -> Option<String> {
    let updates = method == IDENTITY_UPDATE
        || (method == IDENTITY_PLAN
            && PlannedChange::of_params(params) == Some(PlannedChange::Update));
    updates
        .then(|| {
            params
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .flatten()
}

/// The answer of a change: its typed outcome, or its refusal. A caller
/// that is not given the lists of schedules
/// ([`IdentityFamilySurface::lists_schedules`]) is answered without them.
fn outcome_answer(
    surface: &IdentityFamilySurface<'_>,
    outcome: IdentityOutcome,
) -> Result<Value, IdentityRefusal> {
    match outcome {
        IdentityOutcome::Refused(refusal) => Err(refusal),
        outcome if surface.lists_schedules() => Ok(outcome.to_json()),
        outcome => Ok(outcome.without_schedule_lists().to_json()),
    }
}

async fn create(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let call = change_call(surface, CreateWithModels::parse(params.clone())?.into())?;
    outcome_answer(
        surface,
        surface
            .family
            .change(surface.mob, &surface.requester, call)
            .await,
    )
}

/// One change: `params` read as the change's request `T`, asked of the
/// family as the requester's operation.
async fn change_of<T: serde::de::DeserializeOwned>(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
    spec: impl FnOnce(T) -> IdentityChangeSpec,
) -> Result<Value, IdentityRefusal> {
    let call = change_call(surface, spec(parse(params)?))?;
    outcome_answer(
        surface,
        surface
            .family
            .change(surface.mob, &surface.requester, call)
            .await,
    )
}

fn serialized<T: serde::Serialize>(value: &T) -> Result<Value, IdentityRefusal> {
    serde_json::to_value(value).map_err(|error| {
        IdentityRefusal::new(IdentityRefusalKind::Unsupported {
            feature: format!("an answer this build cannot write: {error}"),
        })
    })
}

/// The operation `params` name, for the caller: its own by `request_id`, or
/// the one an outcome named by `operation_id`.
fn named_operation(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<OperationId, IdentityRefusal> {
    parse::<OperationRef>(params)?.resolve(&surface.requester.recorded())
}

impl IdentityFamilySurface<'_> {
    /// Whether the caller reads the operation `operation_id`: its own
    /// always ([`Self::requesters_operations_are_the_callers`]), and
    /// another requester's on the stdio gateway or as a Console caller that
    /// administers the runtime. To every other caller another requester's
    /// operation reads as one nobody asked.
    fn reads_operation(&self, operation_id: &OperationId) -> bool {
        (operation_id.is_of(&self.requester.recorded())
            && self.requesters_operations_are_the_callers())
            || self
                .access
                .is_none_or(|view| view.allows(crate::access::ACTION_RUNTIME_ADMIN))
    }

    /// Whether the operations of this surface's requester are this caller's
    /// own. They are where the requester is the caller: a verified person,
    /// and the stdio gateway's host. A Console caller that is no verified
    /// person is the host on its console surface, as every such caller of
    /// that Console is, so an operation asked there is no one caller's own.
    /// Such a caller reads them where its rules give it `agent.view` with
    /// no resource selector, which every caller the Console's door let
    /// reach this read held before the door admitted a caller who views
    /// some agents by a selector. To a caller admitted by a selector they
    /// read as operations nobody asked: an outcome names the agents its
    /// change made or changed, and one of them may be an agent that caller
    /// may not view.
    fn requesters_operations_are_the_callers(&self) -> bool {
        !matches!(
            &self.requester,
            ChangeRequester::Host {
                operator: false,
                ..
            }
        ) || self
            .access
            .is_none_or(|view| view.allows(crate::access::ACTION_AGENT_VIEW))
    }

    /// `agent` with the open operations the caller reads
    /// ([`Self::reads_operation`]): an operation id names its requester, so
    /// a list or a get names an agent's open operations to a caller exactly
    /// as an operation read would answer them.
    fn shown_operations(&self, agent: &mut AgentSummary) {
        agent
            .open_operations
            .retain(|operation_id| self.reads_operation(operation_id));
    }

    /// Whether the caller is given the list of an agent's schedules, on
    /// the answer of its archive, unarchive and removal and on their plan:
    /// the stdio gateway's caller, and a Console caller that administers
    /// the runtime. A schedule that targets an agent may be anybody's, so
    /// every other caller is told what became of them and how many they
    /// are, and no more.
    fn lists_schedules(&self) -> bool {
        self.access
            .is_none_or(|view| view.allows(crate::access::ACTION_RUNTIME_ADMIN))
    }
}

/// What a withdrawal answers a caller that is neither the verified
/// requester that asked for the held change nor the host's operator.
fn withdrawal_by_neither() -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::DecisionNotFound).with_detail(
        "A held change is withdrawn by the signed-in person that asked for it, or by the host: \
         this caller is neither, and nothing was withdrawn.",
    )
}

async fn withdraw(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    // A held change is withdrawn by the verified requester that asked for
    // it, or by the host's operator. A Console caller that is no verified
    // person is neither, and withdraws nothing.
    if matches!(
        &surface.requester,
        ChangeRequester::Host {
            operator: false,
            ..
        }
    ) {
        return Err(withdrawal_by_neither());
    }
    let operation_id = named_operation(surface, params)?;
    // Another requester's change is none of this caller's to withdraw, and
    // what became of it is none of this caller's to learn here. Where the
    // caller does not read the operation (`reads_operation`, which the
    // operation read asks too), the withdrawal answers what an operation
    // no decision holds answers, before the family is asked and so before
    // anything of the decision is read: a decision that has ended would
    // otherwise say how it ended.
    if !surface.reads_operation(&operation_id) {
        return Err(IdentityRefusal::new(IdentityRefusalKind::DecisionNotFound));
    }
    let withdrawn = surface
        .family
        .withdraw(
            surface.mob,
            &surface.requester,
            WithdrawRequest::new(operation_id),
        )
        .await?;
    serialized(&withdrawn)
}

async fn changes_hold(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let request: ChangesHoldRequest = parse(params)?;
    let hold = surface
        .family
        .changes_hold(surface.mob, &surface.requester, request)
        .await?;
    serialized(&hold)
}

/// The settle of one agent's preparation: `{name, request_id}`, asked of
/// the family as the requester's operation. It answers a change's typed
/// outcome; the family refuses every caller but the host's operator.
async fn settle_preparation(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let request: SettlePreparation = parse(params)?;
    let operation_id = named_request(surface, request.request_id.as_deref())?;
    outcome_answer(
        surface,
        surface
            .family
            .settle_preparation(
                surface.mob,
                &surface.requester,
                SettlePreparationCall::new(operation_id, request.name),
            )
            .await,
    )
}

async fn read(
    surface: &IdentityFamilySurface<'_>,
    read: IdentityRead,
) -> Result<IdentityReadAnswer, IdentityRefusal> {
    surface
        .family
        .read(surface.mob, &surface.requester, read)
        .await
}

async fn get(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let params: GetAgent = parse(params)?;
    let mut agent = surface
        .family
        .get_with_model(surface.mob, &surface.requester, params)
        .await?;
    if let Some(view) = surface.access
        && !view.allows_agent(
            crate::access::ACTION_AGENT_IDENTITY_MANAGE,
            &agent.record.agent.name,
        )
        && let Some(selection) = &mut agent.selection
    {
        selection.model_choices = None;
    }
    surface.shown_operations(&mut agent.record.agent);
    serialized(&agent)
}

async fn list(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let params: ListAgents = parse(params)?;
    match read(surface, IdentityRead::List(params)).await? {
        IdentityReadAnswer::List(mut page) => {
            // A Console caller is listed the agents it may view.
            if let Some(view) = surface.access {
                page.agents.retain(|agent| {
                    view.allows_agent(crate::access::ACTION_AGENT_VIEW, &agent.name)
                });
            }
            for agent in &mut page.agents {
                surface.shown_operations(agent);
            }
            serialized(&page)
        }
        _ => Err(unexpected_answer()),
    }
}

async fn operation(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let operation_id = named_operation(surface, params)?;
    if !surface.reads_operation(&operation_id) {
        return Ok(operation_answer(&operation_id, &OperationState::Unknown));
    }
    match read(surface, IdentityRead::Operation(operation_id.clone())).await? {
        IdentityReadAnswer::Operation(OperationState::Outcome(outcome))
            if !surface.lists_schedules() =>
        {
            Ok(operation_answer(
                &operation_id,
                &OperationState::Outcome(outcome.without_schedule_lists()),
            ))
        }
        IdentityReadAnswer::Operation(state) => Ok(operation_answer(&operation_id, &state)),
        _ => Err(unexpected_answer()),
    }
}

/// The answer of `meta/identity/operation`: the operation's typed outcome,
/// as a change answers it (a refused one included, as a result), or
/// `{"outcome": "unknown", "operation_id"}` for an operation no change
/// committed under and no decision is held for: asking it commits it at
/// most once.
fn operation_answer(operation_id: &OperationId, state: &OperationState) -> Value {
    match state {
        OperationState::Outcome(outcome) => outcome.to_json(),
        _ => json!({
            "outcome": OPERATION_UNKNOWN,
            "operation_id": operation_id.as_str(),
        }),
    }
}

async fn directory(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let params: ReadDirectory = parse(params)?;
    let mut page = surface
        .family
        .directory_with_models(surface.mob, &surface.requester, params)
        .await?;
    if let Some(view) = surface.access {
        page.peers
            .retain(|peer| view.allows_agent(crate::access::ACTION_AGENT_VIEW, &peer.name));
        // Profiles and their models travel together. A selector-only view
        // sees just the agents selected by its rules, not the profiles.
        if !view.allows(crate::access::ACTION_AGENT_VIEW) {
            page.profiles.clear();
        }
    }
    serialized(&page)
}

/// The read of an agent's tools, or of a profile's alone: `{name?,
/// profile?}`. What the surface refuses before the family is asked stands
/// before the family's own answer of whether the caller may change them.
/// A surface that judges a change of tools by its caller's right holds
/// none for a decision: where the family says the host's rules would hold
/// the change, such a surface answers what the change itself would,
/// `approval_unavailable`.
async fn tools(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let params: ReadTools = parse(params)?;
    match read(surface, IdentityRead::Tools(params)).await? {
        IdentityReadAnswer::Tools(mut page) => {
            // Whether somebody can be given a tool here: the stdio
            // gateway's host always; on a Console, once its access
            // configuration lists an administrator.
            page.access_configured = match (surface.access, surface.tools) {
                (Some(view), _) => view.names_an_administrator(),
                (None, SurfaceTools::Left) => true,
                (None, _) => false,
            };
            if let Some(kind) = surface.tools_change_refused {
                page.refuse_change(ToolsChangeRefusal::of(kind));
                page.refuse_entries(if page.access_configured {
                    TOOLS_CHANGE_ACCESS_DENIED
                } else {
                    crate::identity_creation::NO_ACCESS_CONFIGURATION
                });
            } else if matches!(surface.tools, SurfaceTools::ByRight(_)) {
                // A caller this surface judges by right adds single tools
                // alone: a set that changes an agent's families is refused
                // it, so the read offers it no family's enable.
                page.refuse_family_enables(TOOLS_CHANGE_ACCESS_DENIED);
                if page.change == crate::identity_creation::ToolsChange::Held {
                    page.refuse_change(ToolsChangeRefusal::of(
                        IdentityRefusalKind::ApprovalUnavailable.token(),
                    ));
                    page.refuse_entries(TOOLS_CHANGE_ACCESS_DENIED);
                }
            }
            serialized(&page)
        }
        _ => Err(unexpected_answer()),
    }
}

/// The change a plan's params name: `change` is its token, and the other
/// members are that change's own params.
fn planned_change(params: &Value) -> Result<IdentityChangeSpec, IdentityRefusal> {
    let unnamed = || {
        IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
            problem: RequestProblem::Malformed,
        })
        .at(PLAN_CHANGE_MEMBER)
        .with_detail(
            "Name the change to plan: change is create, update, archive, unarchive, remove or \
             adopt, beside that change's own params.",
        )
    };
    let mut members = params.as_object().cloned().ok_or_else(unnamed)?;
    let token = members.remove(PLAN_CHANGE_MEMBER).ok_or_else(unnamed)?;
    let body = Value::Object(members);
    let change = token
        .as_str()
        .and_then(PlannedChange::named)
        .ok_or_else(unnamed)?;
    Ok(match change {
        PlannedChange::Create => CreateWithModels::parse(body)?.into(),
        PlannedChange::Update => IdentityChangeSpec::Update(parse::<UpdateAgent>(&body)?),
        PlannedChange::Archive => IdentityChangeSpec::Archive(parse::<AgentRef>(&body)?),
        PlannedChange::Unarchive => IdentityChangeSpec::Unarchive(parse::<AgentRef>(&body)?),
        PlannedChange::Remove => IdentityChangeSpec::Remove(parse::<AgentRef>(&body)?),
        PlannedChange::Adopt => IdentityChangeSpec::Adopt(parse::<AgentRef>(&body)?),
    })
}

async fn plan(
    surface: &IdentityFamilySurface<'_>,
    params: &Value,
) -> Result<Value, IdentityRefusal> {
    let call = change_call(surface, planned_change(params)?)?;
    match read(surface, IdentityRead::Plan(Box::new(call))).await? {
        IdentityReadAnswer::Plan(plan) if surface.lists_schedules() => serialized(&plan),
        IdentityReadAnswer::Plan(plan) => serialized(&plan.without_schedule_list()),
        // A change of an agent's tools alone: its plan names no change
        // class, and has the same members on the wire.
        IdentityReadAnswer::ToolsPlan(plan) => serialized(&plan),
        _ => Err(unexpected_answer()),
    }
}

/// A family that answered a read with another read's answer.
fn unexpected_answer() -> IdentityRefusal {
    IdentityRefusal::new(IdentityRefusalKind::Unsupported {
        feature: "a read this build's family does not answer".to_owned(),
    })
}

/// What the next start of a mob would do with each of its long-term agents,
/// and where each one's session stands: a read that starts nothing. It is
/// not of the family: it reads the launch's identity runtime, which holds
/// the roster the launch was given.
pub(crate) const IDENTITY_LAUNCH_PREVIEW: &str = "meta/identity/launch_preview";

/// Who asks for a launch preview ([`handle_identity_launch_preview`]).
#[derive(Clone, Copy)]
pub(crate) enum LaunchPreviewCaller<'a> {
    /// The stdio gateway's host: every agent the launch registered, and the
    /// revision of the mob's stored definition.
    Host,
    /// A Console caller, with its view where the Console has an access
    /// configuration: the agents the view shows (every registered agent
    /// where there is no view), and the revision for an administrator of
    /// that configuration alone.
    Console(Option<&'a AccessView>),
}

/// `meta/identity/launch_preview`
/// ([`crate::identity_first::IdentityRuntime::launch_preview`]). The answer
/// promises nothing about a later start, and it names the agents this
/// launch registered only: a stored agent the roster no longer lists is not
/// in it.
///
/// The method takes no parameter. The roster previewed is the one this
/// launch was given, so a request that carries any member is refused: a
/// roster sent with the request would otherwise look previewed and not be.
///
/// A Console caller under a view is answered the agents the view shows,
/// each decided by name and again as its registered record reads it (its
/// profile as its role, and its labels), as the family decides an agent it
/// lists. Nothing is read of an agent the view does not show, Core is asked
/// of none of them, and the answer is the one a launch that registered the
/// shown agents alone would give: it carries no count and no trace of the
/// others. `revision`, the revision of the mob's stored definition, is
/// answered to the host and to an administrator of the Console's access
/// configuration, and to no other caller.
///
/// A read, on a candidate launch too: it writes nothing and wakes no agent.
pub(crate) async fn handle_identity_launch_preview(
    mob: &MobHandle,
    identity_runtime: &crate::identity_first::IdentityRuntime,
    caller: LaunchPreviewCaller<'_>,
    response_id: Value,
    params: &Value,
) -> JsonRpcResponse {
    let answered = |result: Option<Value>, error: Option<JsonRpcError>| JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id.clone(),
        result,
        error,
    };
    let refused = |code: i64, message: String| {
        answered(
            None,
            Some(JsonRpcError {
                code,
                message,
                data: None,
            }),
        )
    };
    match params {
        Value::Null => {}
        Value::Object(members) => {
            if let Some(member) = members.keys().next() {
                return refused(
                    -32602,
                    format!(
                        "unsupported parameter: {member} ({IDENTITY_LAUNCH_PREVIEW} takes none: \
                         it previews the roster this launch was given)"
                    ),
                );
            }
        }
        _ => return refused(-32602, "params must be an object".to_owned()),
    }
    let (view, shows_revision) = match caller {
        LaunchPreviewCaller::Host => (None, true),
        LaunchPreviewCaller::Console(view) => (view, view.is_some_and(AccessView::is_admin)),
    };
    let preview = match view {
        None => identity_runtime.launch_preview().await,
        Some(view) => {
            identity_runtime
                .launch_preview_of(&|spec: &crate::identity_first::DurableAgentSpec| {
                    let name = spec.identity.as_str();
                    view.can_view_agent(name)
                        && view_allows_record(
                            view,
                            crate::access::ACTION_AGENT_VIEW,
                            name,
                            spec.profile.as_str(),
                            &spec.labels,
                        )
                })
                .await
        }
    };
    let preview = match preview {
        Ok(preview) => preview,
        Err(error) => return answered(None, Some(super::identity_json_rpc_error(&error))),
    };
    let mut result = match serde_json::to_value(&preview) {
        Ok(Value::Object(result)) => result,
        Ok(_) => return refused(-32603, "launch preview answer is not an object".to_owned()),
        Err(error) => {
            return refused(
                -32603,
                format!("launch preview answer did not serialize: {error}"),
            );
        }
    };
    if shows_revision {
        match mob.definition_revision().await {
            Ok(Some(revision)) => {
                result.insert("revision".to_owned(), json!(revision));
            }
            // A mob whose log holds no definition has no revision to name.
            Ok(None) => {}
            Err(error) => {
                return refused(
                    -32603,
                    format!(
                        "the revision of the mob's stored definition could not be read: {error}"
                    ),
                );
            }
        }
    }
    answered(Some(Value::Object(result)), None)
}

/// Exercise the same positional input at the Console access check and
/// the typed RPC parser. The latter test checks it against the named form.
#[cfg(test)]
pub(crate) fn positional_tool_override_holders(overrides: &Value) -> (Value, Value) {
    // AgentSet requires a non-null model if supplied, followed by clear_model.
    let set = json!([
        null,
        null,
        null,
        null,
        [],
        null,
        "model-a",
        false,
        null,
        null,
        overrides
    ]);
    let agent = json!([
        "pilot",
        "worker",
        null,
        [],
        null,
        {},
        null,
        [],
        null,
        null,
        overrides
    ]);
    (set, agent)
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Tool overrides gave the family no method that changes anything:
    /// its methods are the fourteen it had and one read
    /// (`meta/identity/tools`), and the member rides the params of three of
    /// the fourteen, the create, the update and the plan of either. So no
    /// door, the stdio gateway's included, gained a path to a change it
    /// lacked: it sets them where it already creates or updates the agent,
    /// and is refused where those are refused.
    #[test]
    fn tool_overrides_ride_existing_methods_and_add_none() {
        assert!(!is_identity_family_mutating_method(IDENTITY_TOOLS_READ));
        assert!(!is_identity_family_operator_method(IDENTITY_TOOLS_READ));
        assert_eq!(
            IDENTITY_FAMILY_METHODS,
            [
                "meta/identity/adopt",
                "meta/identity/get",
                "meta/identity/list",
                "meta/identity/operation",
                "meta/identity/create",
                "meta/identity/update",
                "meta/identity/archive",
                "meta/identity/unarchive",
                "meta/identity/remove",
                "meta/identity/withdraw",
                "meta/identity/changes_hold",
                "meta/identity/directory",
                "meta/identity/plan",
                "meta/identity/settle_preparation",
                "meta/identity/tools",
            ]
        );
        let overrides = json!({ "families": { "memory": "enable" } });
        // Where the member is: a create's agent and an update's `set`, as
        // the method and as the plan of it.
        let created =
            json!({ "agents": [{ "name": "a", "profile": "p", "tool_overrides": overrides }] });
        let updated = json!({ "name": "a", "set": { "tool_overrides": overrides } });
        assert!(carries_tool_overrides(&created));
        assert!(carries_tool_overrides(&updated));
        let mut planned = updated;
        planned[PLAN_CHANGE_MEMBER] = json!("update");
        assert!(carries_tool_overrides(&planned));
        // An empty value still carries them (it resets); a null one and an
        // absent one carry none, and neither does the member anywhere else.
        assert!(carries_tool_overrides(
            &json!({ "name": "a", "set": { "tool_overrides": {} } })
        ));
        for params in [
            json!({ "name": "a", "set": { "tool_overrides": null } }),
            json!({ "name": "a", "set": { "display_name": "A" } }),
            json!({ "agents": [{ "name": "a", "profile": "p" }] }),
            json!({ "name": "a", "tool_overrides": overrides }),
            json!({ "tool_overrides": overrides }),
            json!({}),
        ] {
            assert!(!carries_tool_overrides(&params), "{params}");
        }
    }

    /// The params as written never say "carries none" of a request the
    /// family reads as carrying tool overrides, however it is spelled: a
    /// `set` or an agent written as an array, by position, is read by the
    /// typed request as the members its positions spell, and the lookup on
    /// the params counts it as carrying. The family then refuses the
    /// spelling itself, at its path. The object forms are read alike by
    /// both, and a request without the member by neither.
    #[test]
    fn however_a_request_spells_tool_overrides_the_params_say_no_less_than_the_typed_request() {
        let overrides = json!({ "families": { "shell": "enable" } });
        let (set_by_position, agent_by_position) = positional_tool_override_holders(&overrides);
        let update = |set: Value| {
            json!({
                "name": "scout",
                "expected_spec_digest":
                    "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                "set": set,
            })
        };
        let planned = |mut params: Value, change: &str| {
            params[PLAN_CHANGE_MEMBER] = json!(change);
            params
        };
        let named = update(json!({ "model": "model-a", "tool_overrides": overrides }));
        assert_eq!(
            parse::<UpdateAgent>(&update(set_by_position.clone())).unwrap(),
            parse::<UpdateAgent>(&named).unwrap()
        );
        let scout = Some(CarriedToolOverrides::OfAgent("scout".to_owned()));
        let new_agent = Some(CarriedToolOverrides::OfNewAgent);
        // (method, params, what the typed request reads, where the family
        // refuses the spelling)
        let forms = [
            (
                IDENTITY_UPDATE,
                update(json!({ "tool_overrides": overrides })),
                scout.clone(),
                None,
            ),
            (
                IDENTITY_UPDATE,
                update(json!({ "tool_overrides": {} })),
                scout.clone(),
                None,
            ),
            (IDENTITY_UPDATE, named, scout.clone(), None),
            (
                IDENTITY_UPDATE,
                update(set_by_position.clone()),
                scout.clone(),
                Some("set"),
            ),
            (
                IDENTITY_PLAN,
                planned(update(set_by_position), "update"),
                scout.clone(),
                Some("set"),
            ),
            (
                IDENTITY_UPDATE,
                update(json!({ "tool_overrides": [{ "shell": "enable" }] })),
                scout,
                Some("set.tool_overrides"),
            ),
            (
                IDENTITY_CREATE,
                json!({ "agents": [{ "name": "pilot", "profile": "worker",
                                      "tool_overrides": overrides }] }),
                new_agent.clone(),
                None,
            ),
            (
                IDENTITY_CREATE,
                json!({ "agents": [{ "name": "copilot", "profile": "worker" },
                                   agent_by_position] }),
                new_agent.clone(),
                Some("agents[1]"),
            ),
            (
                IDENTITY_PLAN,
                planned(json!({ "agents": [agent_by_position] }), "create"),
                new_agent,
                Some("agents[0]"),
            ),
            // No member: neither reads one, and nothing is refused.
            (
                IDENTITY_UPDATE,
                update(json!({ "display_name": "Scout" })),
                None,
                None,
            ),
            (
                IDENTITY_UPDATE,
                update(json!({ "tool_overrides": null })),
                None,
                None,
            ),
            (
                IDENTITY_CREATE,
                json!({ "agents": [{ "name": "pilot", "profile": "worker" }] }),
                None,
                None,
            ),
        ];
        for (method, params, typed, refused_at) in forms {
            assert_eq!(
                typed_tool_overrides(method, &params),
                typed,
                "{method} {params}"
            );
            assert!(
                carries_tool_overrides(&params) || typed.is_none(),
                "the params say none where the typed request reads one: {method} {params}"
            );
            assert_eq!(
                written_by_position(method, &params)
                    .map(|refusal| (refusal.kind_token(), refusal.field)),
                refused_at.map(|field| ("invalid_request", Some(field.to_owned()))),
                "{method} {params}"
            );
        }
        // A request the typed request cannot read is refused by the family
        // itself, and the lookup still counts a holder that is no object.
        let unreadable = update(json!("display_name"));
        assert_eq!(typed_tool_overrides(IDENTITY_UPDATE, &unreadable), None);
        assert!(carries_tool_overrides(&unreadable));
        assert!(written_by_position(IDENTITY_UPDATE, &unreadable).is_some());
        assert!(carries_tool_overrides(
            &json!({ "agents": { "0": { "name": "pilot" } } })
        ));
        // Only a create, an update and a plan are read for it.
        assert_eq!(
            written_by_position(IDENTITY_GET, &json!({ "name": "scout", "set": [] })),
            None
        );
    }

    /// A Console caller may name as a peer exactly the agents its access
    /// rules let it view: every agent while access control is not
    /// enforced, and under enforced rules the agents a rule grants
    /// `agent.view` on.
    #[test]
    #[allow(clippy::expect_used)]
    fn a_console_caller_sees_the_agents_its_rules_let_it_view() {
        use crate::access::{ACTION_AGENT_VIEW, AccessControlConfig, AccessController, AccessRule};
        use crate::identity_creation::PeerVisibility;

        let open = AccessController::new(AccessControlConfig::default()).expect("controller");
        let everyone = ViewedAgents(open.view_for_subject(Some("person@example.test")));
        assert!(everyone.sees("scout") && everyone.sees("ledger"));

        let enforced = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![AccessRule {
                id: "views-scout".to_string(),
                actions: vec![ACTION_AGENT_VIEW.to_string()],
                agents: vec!["scout".to_string()],
                ..AccessRule::default()
            }],
            ..AccessControlConfig::default()
        })
        .expect("controller");
        let person = ViewedAgents(enforced.view_for_subject(Some("person@example.test")));
        assert!(person.sees("scout"));
        assert!(!person.sees("ledger"), "no rule lets the caller view it");
        let admin = ViewedAgents(enforced.view_for_subject(Some("root@example.test")));
        assert!(admin.sees("ledger"), "an admin views every agent");
    }

    /// A controller whose rules let everyone view every agent, and deny
    /// `person@example.test` the agents of the role `reviewer` and the
    /// agents that carry the label `tier = sealed`. Its access attributes
    /// hold nothing: a record the family read is all there is to decide on.
    #[allow(clippy::expect_used)]
    fn scoped_denies() -> crate::access::AccessController {
        use crate::access::{
            ACTION_AGENT_VIEW, AccessControlConfig, AccessController, AccessEffect, AccessRule,
        };

        let deny = |id: &str| AccessRule {
            id: id.to_string(),
            effect: AccessEffect::Deny,
            subjects: vec!["person@example.test".to_string()],
            actions: vec![ACTION_AGENT_VIEW.to_string()],
            ..AccessRule::default()
        };
        AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "people".to_string(),
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    roles: vec!["reviewer".to_string()],
                    ..deny("no-reviewer")
                },
                AccessRule {
                    match_labels: std::collections::BTreeMap::from([(
                        "tier".to_string(),
                        "sealed".to_string(),
                    )]),
                    ..deny("nothing-sealed")
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller")
    }

    /// An agent the family read is decided on its own record: a deny that
    /// names a role refuses a record of that profile, whatever the access
    /// attributes hold of the agent's name.
    #[test]
    fn a_console_caller_sees_a_record_as_its_profile_decides() {
        use crate::identity_creation::PeerVisibility;

        let enforced = scoped_denies();
        let plain = std::collections::BTreeMap::new();
        let person = ViewedAgents(enforced.view_for_subject(Some("person@example.test")));
        assert!(person.sees_record("scout", "worker", &plain));
        assert!(
            !person.sees_record("critic", "reviewer", &plain),
            "the deny names the record's profile"
        );
        let other = ViewedAgents(enforced.view_for_subject(Some("other@example.test")));
        assert!(other.sees_record("critic", "reviewer", &plain));
    }

    /// An agent the family read is decided on its own record: a deny that
    /// names a label refuses a record that carries it, whatever the access
    /// attributes hold of the agent's name.
    #[test]
    fn a_console_caller_sees_a_record_as_its_labels_decide() {
        use crate::identity_creation::PeerVisibility;

        let enforced = scoped_denies();
        let plain = std::collections::BTreeMap::new();
        let sealed = std::collections::BTreeMap::from([("tier".to_string(), "sealed".to_string())]);
        let person = ViewedAgents(enforced.view_for_subject(Some("person@example.test")));
        assert!(person.sees_record("scout", "worker", &plain));
        assert!(
            !person.sees_record("vault", "worker", &sealed),
            "the deny names a label the record carries"
        );
        let other = ViewedAgents(enforced.view_for_subject(Some("other@example.test")));
        assert!(other.sees_record("vault", "worker", &sealed));
    }

    /// The same view answers whose tools its caller may change: the agents
    /// the access rules give the caller `agent.tool_grants.manage` on,
    /// each decided on the record it is asked of, by its name, its profile
    /// and its labels. An administrator is given every agent's, and so is
    /// every caller where the rules are not enforced (the Console refuses
    /// such a caller itself). Viewing an agent gives nothing of its tools.
    #[test]
    fn a_console_callers_view_gives_it_the_tools_its_rules_give_it() {
        use crate::access::{
            ACTION_AGENT_TOOL_GRANTS_MANAGE, ACTION_AGENT_VIEW, AccessControlConfig,
            AccessController, AccessRule,
        };
        use crate::identity_creation::PeerVisibility;

        let configured = |enabled: bool| {
            let tools_of = |id: &str, subject: &str| AccessRule {
                id: id.to_string(),
                subjects: vec![subject.to_string()],
                actions: vec![ACTION_AGENT_TOOL_GRANTS_MANAGE.to_string()],
                ..AccessRule::default()
            };
            AccessController::new(AccessControlConfig {
                enabled,
                admins: vec!["root@example.test".to_string()],
                rules: vec![
                    AccessRule {
                        id: "everyone-views".to_string(),
                        actions: vec![ACTION_AGENT_VIEW.to_string()],
                        ..AccessRule::default()
                    },
                    AccessRule {
                        agents: vec!["scout".to_string()],
                        ..tools_of("by-name", "name@example.test")
                    },
                    AccessRule {
                        roles: vec!["worker".to_string()],
                        ..tools_of("by-profile", "profile@example.test")
                    },
                    AccessRule {
                        match_labels: std::collections::BTreeMap::from([(
                            "team".to_string(),
                            "north".to_string(),
                        )]),
                        ..tools_of("by-label", "label@example.test")
                    },
                    // No selector: every agent of the view's mob.
                    tools_of("of-every-agent", "every@example.test"),
                    // Given in another mob: no agent of this one.
                    AccessRule {
                        mobs: vec!["another-mob".to_string()],
                        ..tools_of("in-another-mob", "elsewhere@example.test")
                    },
                ],
                ..AccessControlConfig::default()
            })
            .expect("controller")
        };
        let plain = std::collections::BTreeMap::new();
        let north = std::collections::BTreeMap::from([("team".to_string(), "north".to_string())]);
        let south = std::collections::BTreeMap::from([("team".to_string(), "south".to_string())]);
        // Each record with who the rules give its tools to, beside the
        // person whose right names no selector, who is given every one.
        type Record<'a> = (
            &'a str,
            &'a str,
            &'a std::collections::BTreeMap<String, String>,
            &'a [&'a str],
        );
        let records: [Record<'_>; 6] = [
            (
                "scout",
                "worker",
                &plain,
                &["name@example.test", "profile@example.test"],
            ),
            ("scout", "reviewer", &plain, &["name@example.test"]),
            ("ledger", "worker", &plain, &["profile@example.test"]),
            ("ledger", "reviewer", &north, &["label@example.test"]),
            ("ledger", "reviewer", &south, &[]),
            ("ledger", "reviewer", &plain, &[]),
        ];
        let people = [
            "name@example.test",
            "profile@example.test",
            "label@example.test",
            "views@example.test",
            "elsewhere@example.test",
        ];

        let enforced = configured(true);
        for (name, profile, labels, given) in records {
            for person in people {
                let view = ViewedAgents(enforced.view_for_subject(Some(person)));
                assert_eq!(
                    view.may_change_tools(name, profile, labels),
                    given.contains(&person),
                    "{person}: {name} of {profile} with {labels:?}"
                );
                assert!(
                    view.sees_record(name, profile, labels),
                    "{person} views every agent"
                );
            }
            let every = ViewedAgents(enforced.view_for_subject(Some("every@example.test")));
            assert!(
                every.may_change_tools(name, profile, labels),
                "a right with no selector: {name} of {profile} with {labels:?}"
            );
            let admin = ViewedAgents(enforced.view_for_subject(Some("root@example.test")));
            assert!(admin.may_change_tools(name, profile, labels));
            // A caller the Console does not know is given nothing.
            let unknown = ViewedAgents(enforced.view_for_subject(None));
            assert!(!unknown.may_change_tools(name, profile, labels));
        }

        // Rules not enforced: the view refuses nothing, and the Console
        // refuses every caller who is no administrator before it is asked.
        let open = configured(false);
        for (name, profile, labels, _given) in records {
            for person in people {
                let view = ViewedAgents(open.view_for_subject(Some(person)));
                assert!(view.may_change_tools(name, profile, labels), "{person}");
            }
        }
    }

    /// The same view answers which single tools its caller may add to an
    /// agent: only a tool that a rule of the caller names as a unit of
    /// `agent.tools.assign`, on the agents that rule selects, and never one
    /// a deny rule covers. No rule shape written before the action existed
    /// gives a tool: not `*`, not `agent.*`, not the bare action, not the
    /// administrative actions a rule can give. An administrator the
    /// configuration lists may add every tool; where the rules are not
    /// enforced nobody else may add any.
    #[test]
    fn a_console_callers_view_gives_it_only_the_tools_a_rule_names() {
        use crate::access::{
            ACTION_AGENT_TOOL_GRANTS_MANAGE, ACTION_AGENT_TOOLS_ASSIGN, AccessControlConfig,
            AccessController, AccessEffect, AccessRule, validate_access_config,
        };
        use crate::identity_creation::PeerVisibility;

        let unit = |tool: &str| format!("{ACTION_AGENT_TOOLS_ASSIGN}:{tool}");
        let rule = |id: &str, subject: &str, actions: Vec<String>| AccessRule {
            id: id.to_string(),
            subjects: vec![subject.to_string()],
            actions,
            ..AccessRule::default()
        };
        let config = |enabled: bool| AccessControlConfig {
            enabled,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                rule("everything", "star@example.test", vec!["*".to_string()]),
                rule(
                    "every-agent-action",
                    "agents@example.test",
                    vec!["agent.*".to_string()],
                ),
                rule(
                    "bare",
                    "bare@example.test",
                    vec![ACTION_AGENT_TOOLS_ASSIGN.to_string()],
                ),
                rule(
                    "administrative",
                    "ruled@example.test",
                    vec![
                        "runtime.admin".to_string(),
                        "access.admin".to_string(),
                        ACTION_AGENT_TOOL_GRANTS_MANAGE.to_string(),
                    ],
                ),
                rule("one-unit", "one@example.test", vec![unit("task_list")]),
                AccessRule {
                    roles: vec!["worker".to_string()],
                    ..rule(
                        "two-units-on-workers",
                        "two@example.test",
                        vec![unit("task_list"), unit("task_create")],
                    )
                },
                rule(
                    "two-units",
                    "denied@example.test",
                    vec![unit("task_list"), unit("task_create")],
                ),
                AccessRule {
                    effect: AccessEffect::Deny,
                    ..rule(
                        "deny-one-unit",
                        "denied@example.test",
                        vec![unit("task_create")],
                    )
                },
                rule(
                    "unit-under-a-wide-deny",
                    "barred@example.test",
                    vec![unit("task_list")],
                ),
                AccessRule {
                    effect: AccessEffect::Deny,
                    ..rule(
                        "deny-every-agent-action",
                        "barred@example.test",
                        vec!["agent.*".to_string()],
                    )
                },
            ],
            ..AccessControlConfig::default()
        };
        validate_access_config(&config(true)).expect("a unit entry is a known action");
        let mut unnamed = config(true);
        unnamed.rules[4].actions = vec![format!("{ACTION_AGENT_TOOLS_ASSIGN}:")];
        assert!(
            validate_access_config(&unnamed).is_err(),
            "an entry that names no tool is no action"
        );

        let plain = std::collections::BTreeMap::new();
        let gives =
            |controller: &AccessController, person: Option<&str>, role: &str, tool: &str| {
                ViewedAgents(controller.view_for_subject(person))
                    .may_assign_tool("scout", role, &plain, tool)
            };
        let enforced = AccessController::new(config(true)).expect("controller");
        // (person, the agent's profile, tool, given)
        for (person, role, tool, given) in [
            ("star@example.test", "worker", "task_list", false),
            ("agents@example.test", "worker", "task_list", false),
            ("bare@example.test", "worker", "task_list", false),
            ("ruled@example.test", "worker", "task_list", false),
            ("one@example.test", "worker", "task_list", true),
            ("one@example.test", "reviewer", "task_list", true),
            ("one@example.test", "worker", "task_create", false),
            ("two@example.test", "worker", "task_list", true),
            ("two@example.test", "worker", "task_create", true),
            ("two@example.test", "reviewer", "task_list", false),
            ("denied@example.test", "worker", "task_list", true),
            ("denied@example.test", "worker", "task_create", false),
            ("barred@example.test", "worker", "task_list", false),
            ("nobody@example.test", "worker", "task_list", false),
            ("root@example.test", "worker", "task_list", true),
            ("root@example.test", "reviewer", "any_tool_at_all", true),
        ] {
            assert_eq!(
                gives(&enforced, Some(person), role, tool),
                given,
                "{person}: {tool} on an agent of {role}"
            );
        }
        assert!(
            !gives(&enforced, None, "worker", "task_list"),
            "a caller nobody knows"
        );

        // Rules not enforced: no rule gives anybody a tool; the listed
        // administrator still holds every one.
        let open = AccessController::new(config(false)).expect("controller");
        for person in ["one@example.test", "two@example.test", "star@example.test"] {
            assert!(
                !gives(&open, Some(person), "worker", "task_list"),
                "{person}"
            );
        }
        assert!(gives(
            &open,
            Some("root@example.test"),
            "worker",
            "task_list"
        ));
        assert!(
            enforced
                .view_for_subject(Some("one@example.test"))
                .names_an_administrator()
        );
        let nobody_listed =
            AccessController::new(AccessControlConfig::default()).expect("controller");
        assert!(
            !nobody_listed
                .view_for_subject(None)
                .names_an_administrator()
        );
    }

    /// How a surface judges a change of tools is told to the family as it
    /// is, so the family refuses a change from a surface that judges by
    /// right when the call has no view to ask. Only a surface that refuses
    /// its caller every change answers a request before the family reads
    /// it for that; a surface that refuses every change, or judges by
    /// right, has a refusal of its own to answer with, and a surface that
    /// leaves the change to the family has none.
    #[test]
    fn the_family_is_told_how_its_surface_judges_a_change_of_tools() {
        use crate::identity_creation::ToolsBySurface;
        fn denied(_agent: Option<&str>) -> JsonRpcError {
            JsonRpcError {
                code: -32030,
                message: String::new(),
                data: None,
            }
        }
        let left = SurfaceTools::Left;
        let refused = SurfaceTools::Refused(denied);
        let refused_alone = SurfaceTools::RefusedAlone(denied);
        let by_right = SurfaceTools::ByRight(denied);
        assert_eq!(left.as_the_family_reads_it(), ToolsBySurface::Left);
        assert_eq!(refused.as_the_family_reads_it(), ToolsBySurface::Refused);
        assert_eq!(
            refused_alone.as_the_family_reads_it(),
            ToolsBySurface::Refused
        );
        assert_eq!(by_right.as_the_family_reads_it(), ToolsBySurface::ByRight);
        assert!(refused.refuses_every_change().is_some());
        assert!(refused_alone.refuses_every_change().is_some());
        assert!(by_right.refuses_every_change().is_none());
        assert!(left.refuses_every_change().is_none());
        assert!(refused.denied().is_some());
        assert!(refused_alone.denied().is_some());
        assert!(by_right.denied().is_some());
        assert!(left.denied().is_none());
    }

    /// The surface's own answer to a change of tools the family refused
    /// for it names the entry of the choice the family refused, and only
    /// that. A family asked by a caller who adds single tools alone is
    /// answered with the family's place in the request as `field`, on an
    /// update and on a create; a refusal of the member as a whole says no
    /// field, as before, though the family's refusal holds one.
    #[test]
    fn the_surfaces_answer_names_the_entry_of_the_choice_the_family_refused() {
        fn denied(agent: Option<&str>) -> JsonRpcError {
            JsonRpcError {
                code: -32030,
                message: "access denied".to_owned(),
                data: Some(json!({"kind": "access_denied", "resource": agent})),
            }
        }
        let refusal =
            |field: &str| IdentityRefusal::new(IdentityRefusalKind::ToolsChangeDenied).at(field);
        let of_a_family =
            refusal("set.tool_overrides.families.builtins").refused_by_the_surface_at_its_entry();
        let of_a_created_agents_family = refusal("agents[1].tool_overrides.families.memory")
            .refused_by_the_surface_at_its_entry();
        let of_the_member = refusal("set.tool_overrides").refused_by_the_surface();

        let answered = answered_by_the_surface(denied, Some("scout"), &of_a_family);
        assert_eq!(answered.code, -32030);
        assert_eq!(answered.message, "access denied");
        assert_eq!(
            answered.data,
            Some(json!({
                "kind": "access_denied",
                "resource": "scout",
                "field": "set.tool_overrides.families.builtins",
            }))
        );
        assert_eq!(
            answered_by_the_surface(denied, None, &of_a_created_agents_family).data,
            Some(json!({
                "kind": "access_denied",
                "resource": null,
                "field": "agents[1].tool_overrides.families.memory",
            }))
        );
        assert_eq!(
            answered_by_the_surface(denied, Some("scout"), &of_the_member).data,
            Some(json!({"kind": "access_denied", "resource": "scout"})),
            "the member as a whole: no field"
        );
    }
    use crate::identity_creation::{AgentChangeState, AgentOutcome, Requester, Sha256Digest};

    const DIGEST: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000001";

    /// The 14 methods, in the order an application needs them: the four it
    /// moves its existing agents with first.
    #[test]
    fn the_family_registry_is_the_fifteen_methods_and_its_write_split() {
        assert_eq!(
            IDENTITY_FAMILY_METHODS,
            &[
                "meta/identity/adopt",
                "meta/identity/get",
                "meta/identity/list",
                "meta/identity/operation",
                "meta/identity/create",
                "meta/identity/update",
                "meta/identity/archive",
                "meta/identity/unarchive",
                "meta/identity/remove",
                "meta/identity/withdraw",
                "meta/identity/changes_hold",
                "meta/identity/directory",
                "meta/identity/plan",
                "meta/identity/settle_preparation",
                "meta/identity/tools",
            ]
        );
        let writers: Vec<&str> = IDENTITY_FAMILY_METHODS
            .iter()
            .copied()
            .filter(|method| is_identity_family_mutating_method(method))
            .collect();
        assert_eq!(
            writers,
            [
                "meta/identity/adopt",
                "meta/identity/create",
                "meta/identity/update",
                "meta/identity/archive",
                "meta/identity/unarchive",
                "meta/identity/remove",
                "meta/identity/withdraw",
                "meta/identity/changes_hold",
                "meta/identity/settle_preparation",
            ]
        );
        // The identity reads the family does not own stay outside it.
        for method in [
            "meta/identity/warm",
            "meta/identity/guidance_status",
            "meta/identity/launch_preview",
            "meta/identity/resolved_tools",
            "meta/identity/routing_status",
        ] {
            assert!(!is_identity_family_method(method), "{method}");
        }
        assert_eq!(IDENTITY_LAUNCH_PREVIEW, "meta/identity/launch_preview");
    }

    /// A candidate launch refuses every writer of the family and serves
    /// every read, the preview of the mob's next start among them: a
    /// candidate is where that preview is read before the authoritative
    /// launch starts.
    #[test]
    fn a_candidate_launch_refuses_the_writers_and_serves_the_reads() {
        assert!(
            crate::rpc::candidate_launch_refusal(
                false,
                None,
                IDENTITY_LAUNCH_PREVIEW,
                &json!({}),
                json!(7)
            )
            .is_none(),
            "a candidate launch serves the launch preview"
        );
        for method in IDENTITY_FAMILY_METHODS {
            let refusal =
                crate::rpc::candidate_launch_refusal(false, None, method, &json!({}), json!(7));
            assert_eq!(
                refusal.is_some(),
                is_identity_family_mutating_method(method),
                "{method}"
            );
            if let Some(refusal) = refusal {
                let error = refusal.error.expect("a refusal is an error");
                assert_eq!(error.code, -32047, "{method}");
                assert_eq!(error.data, Some(json!({ "kind": "candidate_launch" })));
            }
            assert!(
                crate::rpc::candidate_launch_refusal(true, None, method, &json!({}), json!(7))
                    .is_none(),
                "an authoritative launch serves {method}"
            );
        }
    }

    /// The refusal envelope: one code, the refusal's sentence, and `data`
    /// with `kind`, `field`, `retryable`, `detail` and the kind's members.
    #[test]
    fn every_refusal_is_the_one_code_with_the_typed_data() {
        let refusal = IdentityRefusal::new(IdentityRefusalKind::StaleSpec {
            current_digest: Sha256Digest::parse(DIGEST).expect("a digest"),
            current_revision: Some(4),
        })
        .at("expected_spec_digest");
        let error = refused(&refusal);
        assert_eq!(error.code, IDENTITY_REFUSED_CODE);
        assert_eq!(error.code, -32058);
        assert_eq!(error.message, refusal.detail());
        assert_eq!(
            error.data,
            Some(json!({
                "kind": "stale_spec",
                "field": "expected_spec_digest",
                "retryable": false,
                "detail": refusal.detail(),
                "current_digest": DIGEST,
                "current_revision": 4,
            }))
        );
        let held = refused(&IdentityRefusal::new(IdentityRefusalKind::ChangesHeld));
        assert_eq!(
            held.data.expect("data")["retryable"],
            json!(true),
            "a retryable kind says so"
        );
    }

    /// Params that are not what a method takes are refused typed, before
    /// the family is asked: an unknown member, a missing one, and a plan
    /// that names no change.
    #[test]
    fn malformed_params_are_refused_invalid_request_before_the_family() {
        let agent: AgentRef = parse(&json!({
            "request_id": "r-1",
            "name": "scout",
            "expected_spec_digest": DIGEST,
        }))
        .expect("the change of one agent");
        assert_eq!(agent.name, "scout");
        let unknown = parse::<AgentRef>(&json!({
            "request_id": "r-1",
            "name": "scout",
            "expected_spec_digest": DIGEST,
            "identity": "scout",
        }))
        .expect_err("an unknown member");
        assert_eq!(unknown.kind_token(), "invalid_request");
        assert!(unknown.detail().contains("identity"), "{unknown}");
        let missing = parse::<AgentRef>(&json!({ "request_id": "r-1", "name": "scout" }))
            .expect_err("no digest");
        assert_eq!(missing.kind_token(), "invalid_request");
        assert!(
            missing.detail().contains("expected_spec_digest"),
            "{missing}"
        );
        let not_an_object = parse::<AgentRef>(&json!(["r-1"])).expect_err("params are an object");
        assert_eq!(not_an_object.kind_token(), "invalid_request");

        let planned = planned_change(&json!({
            "change": "remove",
            "request_id": "r-2",
            "name": "scout",
            "expected_spec_digest": DIGEST,
        }))
        .expect("a planned removal");
        assert_eq!(planned.token(), "remove");
        assert_eq!(planned.request_id(), Some("r-2"));
        for params in [
            json!({ "name": "scout", "expected_spec_digest": DIGEST }),
            json!({ "change": "reset", "name": "scout", "expected_spec_digest": DIGEST }),
            json!({ "change": 7 }),
        ] {
            let refusal = planned_change(&params).expect_err("no change named");
            assert_eq!(refusal.kind_token(), "invalid_request", "{params}");
            assert_eq!(refusal.field.as_deref(), Some("change"), "{params}");
        }
    }

    /// The changes a plan plans are one table. The family reads a plan of
    /// every kind in it as that change, whose own token is the kind's, and
    /// reads no token the table does not hold: its parser matches the kind,
    /// so it has an arm for every kind and for nothing else. Each kind names
    /// the method that makes its change, a writer of the family, and the
    /// refusal of a plan that names no change spells every kind.
    #[test]
    fn a_plans_change_is_one_table_and_the_family_reads_every_kind_of_it() {
        let params_of = |change: PlannedChange| {
            let mut params = match change {
                PlannedChange::Create => {
                    json!({ "agents": [{ "name": "scout", "profile": "worker" }] })
                }
                PlannedChange::Update
                | PlannedChange::Archive
                | PlannedChange::Unarchive
                | PlannedChange::Remove
                | PlannedChange::Adopt => {
                    json!({ "name": "scout", "expected_spec_digest": DIGEST })
                }
            };
            params[PLAN_CHANGE_MEMBER] = json!(change.token());
            params
        };
        for change in PlannedChange::ALL {
            let params = params_of(change);
            assert_eq!(PlannedChange::of_params(&params), Some(change), "{params}");
            let planned = planned_change(&params).expect("a planned change");
            assert_eq!(
                planned.token(),
                change.token(),
                "a plan of {change:?} is read as that change"
            );
            assert!(
                is_identity_family_mutating_method(change.method()),
                "{change:?} names a writer of the family"
            );
        }
        assert_eq!(
            PlannedChange::ALL.map(|change| (change.token(), change.method())),
            [
                ("create", "meta/identity/create"),
                ("update", "meta/identity/update"),
                ("archive", "meta/identity/archive"),
                ("unarchive", "meta/identity/unarchive"),
                ("remove", "meta/identity/remove"),
                ("adopt", "meta/identity/adopt"),
            ]
        );

        let unnamed = planned_change(&json!({ "name": "scout" })).expect_err("no change named");
        for change in PlannedChange::ALL {
            assert!(
                unnamed.detail().contains(change.token()),
                "the refusal names {change:?}: {unnamed}"
            );
        }
        // A token the table does not hold names no change, to the family
        // and to a reader of the params as written alike.
        for token in [
            json!("reset"),
            json!("plan"),
            json!("Create"),
            json!(" create"),
            json!(""),
            json!(7),
            json!(null),
            json!(["create"]),
        ] {
            let params =
                json!({ "change": token, "name": "scout", "expected_spec_digest": DIGEST });
            assert_eq!(PlannedChange::of_params(&params), None, "{params}");
            let refusal = planned_change(&params).expect_err("no change named");
            assert_eq!(
                refusal.field.as_deref(),
                Some(PLAN_CHANGE_MEMBER),
                "{params}"
            );
        }
        for params in [json!(["create"]), json!("create"), json!(null)] {
            assert_eq!(PlannedChange::of_params(&params), None, "{params}");
            assert!(planned_change(&params).is_err(), "{params}");
        }
    }

    /// The operation a read or a withdrawal names: the caller's own by
    /// `request_id`, namespaced by the requester, or the one an outcome
    /// named; and what the operation read answers.
    #[test]
    fn an_operation_is_named_by_the_callers_request_id_or_by_an_outcomes_operation_id() {
        let stdio = stdio_requester();
        assert_eq!(
            stdio.recorded(),
            Requester::Host {
                surface: "rpc".to_owned()
            }
        );
        let own = OperationId::for_request(&stdio.recorded(), "r-1").expect("an id");
        assert!(own.as_str().starts_with("host."), "{own}");
        assert!(own.as_str().ends_with(".r-1"), "{own}");
        let person = console_requester(Some("person-1"));
        assert_eq!(
            person.recorded(),
            Requester::Human {
                principal: "person-1".to_owned()
            }
        );
        let theirs = OperationId::for_request(&person.recorded(), "r-1").expect("an id");
        assert_ne!(
            own, theirs,
            "one request id, two requesters, two operations"
        );
        assert_eq!(
            console_requester(None).recorded(),
            Requester::Host {
                surface: "console".to_owned()
            }
        );
        assert_eq!(
            console_requester(Some("  ")).recorded(),
            console_requester(None).recorded(),
            "a blank key is no person"
        );
        assert_eq!(
            operation_answer(&own, &OperationState::Unknown),
            json!({ "outcome": "unknown", "operation_id": own.as_str() })
        );
        let done = IdentityOutcome::Done {
            operation_id: own.clone(),
            agents: vec![AgentOutcome::new("scout", AgentChangeState::Committed)],
        };
        assert_eq!(
            operation_answer(&own, &OperationState::Outcome(done.clone())),
            done.to_json()
        );
        assert_eq!(done.to_json()["outcome"], json!("done"));
    }

    /// A caller that is neither the requester of a held change nor the
    /// host's operator withdraws nothing, and is told so in a sentence with
    /// single spaces between the words: a caller shows the sentence as it is
    /// given.
    #[test]
    fn a_withdrawal_by_neither_says_its_sentence_with_single_spaces() {
        let refusal = withdrawal_by_neither();
        assert_eq!(refusal.kind_token(), "decision_not_found");
        assert_eq!(
            refusal.detail(),
            "A held change is withdrawn by the signed-in person that asked for it, or by the \
             host: this caller is neither, and nothing was withdrawn."
        );
    }
}
